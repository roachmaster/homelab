//! Offline cryptographic checks for the historical SQL migration chain
//! (`0028`, `0029`, `0031`, `0056`, `0059`, `0070`, `0093`, `0095`, `0096`) and their
//! management verifiers.
//!
//! Applied migrations are immutable once executed on the live `forge_agent`
//! database. Repo-wide refactors must never rewrite historical SQL bodies
//! whose `pg_proc.prosrc` SHA-256 digests are pinned by downstream migrations
//! and `management/verify*.sql`.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn sql_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .expect("repo root")
        .join("src/resources/deploy/mission-control/sql")
}

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn extract_dollar_quoted_body(sql: &str, header_prefix: &str, tag: &str) -> String {
    let start = sql
        .find(header_prefix)
        .unwrap_or_else(|| panic!("missing function header `{header_prefix}`"));
    let open = format!("AS ${tag}$");
    let body_start = sql[start..]
        .find(&open)
        .unwrap_or_else(|| panic!("missing `{open}` after `{header_prefix}`"))
        + start
        + open.len();
    let close = format!("${tag}$;");
    let body_end = sql[body_start..]
        .find(&close)
        .unwrap_or_else(|| panic!("missing `{close}` for `{header_prefix}`"))
        + body_start;
    sql[body_start..body_end].to_string()
}

fn parse_verify_sha_table(sql: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in sql.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("('") else {
            continue;
        };
        let Some((sig, after_sig)) = rest.split_once("','") else {
            continue;
        };
        let Some((sha, _)) = after_sig.split_once('\'') else {
            continue;
        };
        if sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            map.insert(sig.to_string(), sha.to_string());
        }
    }
    map
}

fn parse_m56_patch_blocks(sql: &str) -> Vec<(String, String, String, String)> {
    let mut blocks = Vec::new();
    let mut cursor = 0;
    let marker = "DECLARE signature text:='";
    while let Some(rel) = sql[cursor..].find(marker) {
        let sig_start = cursor + rel + marker.len();
        let sig_end = sql[sig_start..]
            .find("';before text:='")
            .expect("before marker")
            + sig_start;
        let signature = sql[sig_start..sig_end].to_string();

        let before_start = sig_end + "';before text:='".len();
        let before_end = sql[before_start..]
            .find("';after text:='")
            .expect("after marker")
            + before_start;
        let before = sql[before_start..before_end].replace("''", "'");

        let after_start = before_end + "';after text:='".len();
        let after_end = sql[after_start..]
            .find("';definition text;")
            .expect("definition marker")
            + after_start;
        let after = sql[after_start..after_end].replace("''", "'");

        let sha_marker = "FROM pg_proc WHERE oid=signature::regprocedure)<>'";
        let sha_start = sql[after_end..]
            .find(sha_marker)
            .expect("predecessor sha check")
            + after_end
            + sha_marker.len();
        let expected_sha = sql[sha_start..sha_start + 64].to_string();

        blocks.push((signature, before, after, expected_sha));
        cursor = sha_start + 64;
    }
    blocks
}

#[test]
fn m28_and_m29_preserve_applied_historical_backend_suites_path() {
    let dir = sql_dir();
    let m28 = std::fs::read_to_string(dir.join("migrations/0028_post_merge_verification.sql"))
        .expect("read 0028");
    let m29 = std::fs::read_to_string(dir.join("migrations/0029_delivery_automation.sql"))
        .expect("read 0029");

    // Historical M28/M29 v2 check literals must stay at their live-applied path.
    assert!(
        m28.contains("\"deploy/mission-control/backend-suites.py\""),
        "0028 historical backend-suites.py path drifted"
    );
    assert!(
        !m28.contains("\"src/resources/deploy/mission-control/backend-suites.py\""),
        "0028 must not rewrite historical applied migration literals"
    );
    assert!(
        m29.contains("\"deploy/mission-control/backend-suites.py\""),
        "0029 historical backend-suites.py path drifted"
    );
    assert!(
        !m29.contains("\"src/resources/deploy/mission-control/backend-suites.py\""),
        "0029 must not rewrite historical applied migration literals"
    );
}

#[test]
fn m31_to_m56_to_m59_to_m93_prosrc_hash_chain_is_intact_from_empty() {
    let dir = sql_dir();
    let f31 = std::fs::read_to_string(dir.join("fragments/0031_ci_stage_receipts.sql"))
        .expect("read 0031 fragment");
    let m56 = std::fs::read_to_string(dir.join("migrations/0056_native_ci_verifier.sql"))
        .expect("read 0056");
    let m59 = std::fs::read_to_string(dir.join("migrations/0059_native_ci_v4_script_tests.sql"))
        .expect("read 0059");
    let verify_v4 = std::fs::read_to_string(dir.join("management/verify-native-ci-v4.sql"))
        .expect("read verify-native-ci-v4");
    let verify_m59 =
        std::fs::read_to_string(dir.join("management/verify-native-ci-v4-script-tests.sql"))
            .expect("read verify-native-ci-v4-script-tests");

    let v4_pins = parse_verify_sha_table(&verify_v4);
    let m59_pins = parse_verify_sha_table(&verify_m59);

    // 1. M31 delivery_main_receipt_valid must match M56's predecessor SHA-256 and before literal.
    let m31_body = extract_dollar_quoted_body(
        &f31,
        "CREATE OR REPLACE FUNCTION forge_agent.delivery_main_receipt_valid(",
        "fn",
    );
    let m31_sha = sha256_hex(&m31_body);

    let blocks = parse_m56_patch_blocks(&m56);
    assert_eq!(blocks.len(), 9, "expected all 9 M56 DO patch blocks");

    let mut saw_delivery_main = false;
    for (sig, before, after, expected_before_sha) in &blocks {
        let before_sha = sha256_hex(before);
        assert_eq!(
            &before_sha, expected_before_sha,
            "M56 before literal does not match predecessor SHA-256 for {sig}"
        );
        let after_sha = sha256_hex(after);
        let pinned_after_sha = v4_pins
            .get(sig)
            .unwrap_or_else(|| panic!("missing verify-native-ci-v4 pin for {sig}"));
        assert_eq!(
            &after_sha, pinned_after_sha,
            "M56 after literal does not match verify-native-ci-v4.sql pin for {sig}"
        );
        if sig == "forge_agent.delivery_main_receipt_valid(jsonb,jsonb,text)" {
            saw_delivery_main = true;
            assert_eq!(
                &m31_sha, expected_before_sha,
                "M31 delivery_main_receipt_valid prosrc SHA-256 drifted from M56 predecessor expectation"
            );
            assert_eq!(
                &m31_body, before,
                "M31 delivery_main_receipt_valid body drifted from M56 before literal"
            );
        }
    }
    assert!(
        saw_delivery_main,
        "missing delivery_main_receipt_valid block in 0056"
    );

    // 2. M56 _native_ci_v4_main_receipt_valid must match M59's predecessor SHA-256
    //    and verify-native-ci-v4.sql, and after M59's replace() must match
    //    verify-native-ci-v4-script-tests.sql.
    let v4_sig = "forge_agent._native_ci_v4_main_receipt_valid(jsonb,jsonb,text)";
    let v4_body = extract_dollar_quoted_body(
        &m56,
        "CREATE FUNCTION forge_agent._native_ci_v4_main_receipt_valid(",
        "native_v4",
    );
    let v4_sha = sha256_hex(&v4_body);
    assert_eq!(
        &v4_sha,
        v4_pins.get(v4_sig).expect("v4 pin"),
        "M56 _native_ci_v4_main_receipt_valid prosrc drifted from verify-native-ci-v4.sql"
    );
    let m59_expected_marker = "FROM pg_proc WHERE oid=signature::regprocedure)<>'";
    let m59_sha_pos =
        m59.find(m59_expected_marker).expect("M59 sha check") + m59_expected_marker.len();
    let m59_expected_sha = &m59[m59_sha_pos..m59_sha_pos + 64];
    assert_eq!(
        v4_sha, m59_expected_sha,
        "M56 _native_ci_v4_main_receipt_valid prosrc drifted from M59 predecessor expectation"
    );

    let old_cmd = m59.split("$m59_old$").nth(1).expect("m59 old_cmd");
    let new_cmd = m59.split("$m59_new$").nth(1).expect("m59 new_cmd");
    assert_eq!(
        v4_body.matches(old_cmd).count(),
        2,
        "M59 expects exactly 2 script-tests occurrences in _native_ci_v4_main_receipt_valid"
    );
    let post_m59_body = v4_body.replace(old_cmd, new_cmd);
    let post_m59_sha = sha256_hex(&post_m59_body);
    assert_eq!(
        &post_m59_sha,
        m59_pins.get(v4_sig).expect("m59 pin"),
        "post-M59 _native_ci_v4_main_receipt_valid prosrc drifted from verify-native-ci-v4-script-tests.sql"
    );

    // M93 pins the installed M59 body and changes only the four system-node argv entries.
    let m93 =
        std::fs::read_to_string(dir.join("migrations/0093_native_ci_v4_system_node_package.sql"))
            .expect("read 0093");
    let verify_m93 =
        std::fs::read_to_string(dir.join("management/verify-native-ci-v4-system-node-package.sql"))
            .expect("read verify-native-ci-v4-system-node-package");
    let m93_pins = parse_verify_sha_table(&verify_m93);
    let m93_expected_marker = "FROM pg_proc WHERE oid=signature::regprocedure) IS DISTINCT FROM '";
    let m93_sha_pos =
        m93.find(m93_expected_marker).expect("M93 sha check") + m93_expected_marker.len();
    assert_eq!(
        post_m59_sha,
        &m93[m93_sha_pos..m93_sha_pos + 64],
        "M59 prosrc drifted from M93 predecessor expectation"
    );

    let old_arg = m93.split("$m93_old$").nth(1).expect("m93 old_arg");
    let new_arg = m93.split("$m93_new$").nth(1).expect("m93 new_arg");
    assert_eq!(post_m59_body.matches(old_arg).count(), 4);
    let post_m93_body = post_m59_body.replace(old_arg, new_arg);
    assert_eq!(
        &sha256_hex(&post_m93_body),
        m93_pins.get(v4_sig).expect("m93 pin"),
        "post-M93 prosrc drifted from verify-native-ci-v4-system-node-package.sql"
    );
}

fn replace_ident_token(source: &str, from: &str, to: &str) -> String {
    let bytes = source.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < bytes.len() {
        if source[i..].starts_with(from) {
            let prev_ok = i == 0 || !is_ident(bytes[i - 1]);
            let next_i = i + from.len();
            let next_ok = next_i == bytes.len() || !is_ident(bytes[next_i]);
            if prev_ok && next_ok {
                out.push_str(to);
                i = next_i;
                continue;
            }
        }
        let ch = source[i..].chars().next().expect("valid utf-8");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[test]
fn m70_to_m95_external_observation_checkpoint_chain_and_disambiguation_are_intact() {
    let dir = sql_dir();
    let sig =
        "forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb)";
    let apply = std::fs::read_to_string(dir.join("apply.sql")).expect("read apply.sql");
    let m70 = std::fs::read_to_string(dir.join("migrations/0070_expired_merge_observation.sql"))
        .expect("read 0070");
    let m95 = std::fs::read_to_string(
        dir.join("migrations/0095_external_observation_checkpoint_disambiguation.sql"),
    )
    .expect("read 0095");
    let verify_m70 =
        std::fs::read_to_string(dir.join("management/verify-expired-merge-observation.sql"))
            .expect("read verify-expired-merge-observation");
    let verify_m95 = std::fs::read_to_string(
        dir.join("management/verify-external-observation-checkpoint-disambiguation.sql"),
    )
    .expect("read verify-external-observation-checkpoint-disambiguation");

    // 1. apply.sql wires 0095 after 0094 with its exact ledger name.
    let pos_94 = apply
        .find("\\ir migrations/0094_claim_workspace_order_binding.sql")
        .expect("0094 in apply.sql");
    let pos_95 = apply
        .find("\\ir migrations/0095_external_observation_checkpoint_disambiguation.sql")
        .expect("0095 in apply.sql");
    assert!(pos_95 > pos_94, "0095 must appear after 0094 in apply.sql");
    assert!(
        apply.contains("VALUES(95,'external_observation_checkpoint_disambiguation')"),
        "apply.sql must record version 95 external_observation_checkpoint_disambiguation"
    );

    // 2. M70 stays byte-immutable and matches both verify-expired-merge-observation.sql
    //    and M95's predecessor SHA-256 guard.
    let m70_body = extract_dollar_quoted_body(
        &m70,
        "CREATE FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(",
        "fn",
    );
    let m70_sha = sha256_hex(&m70_body);
    let m70_pins = parse_verify_sha_table(&verify_m70);
    assert_eq!(
        &m70_sha,
        m70_pins.get(sig).expect("m70 verify pin"),
        "M70 external_observation_checkpoint prosrc drifted from verify-expired-merge-observation.sql"
    );
    assert!(
        m95.contains(&format!("IS DISTINCT FROM '{m70_sha}'")),
        "M95 must pin M70 predecessor prosrc SHA-256 before CREATE OR REPLACE"
    );
    assert!(
        verify_m70.contains("\\ir verify-external-observation-checkpoint-disambiguation.sql")
            && verify_m70.contains("WHERE version=95"),
        "verify-expired-merge-observation.sql must delegate M95 verification"
    );

    // 3. M95 preserves role/security/grant attributes and matches verify pin.
    assert!(m95.contains("SET LOCAL ROLE forge_agent_owner;"));
    assert!(m95.contains(
        "CREATE OR REPLACE FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(p_id uuid,p_gen integer,p_token uuid,p_result jsonb)\nRETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $fn$"
    ));
    assert!(m95.contains(
        "REVOKE ALL ON FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb) FROM PUBLIC;"
    ));
    assert!(m95.contains(
        "GRANT EXECUTE ON FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(uuid,integer,uuid,jsonb) TO forge_coding_reconciler;"
    ));
    assert!(
        verify_m95.contains("version=95 AND name='external_observation_checkpoint_disambiguation'")
    );

    let m95_body = extract_dollar_quoted_body(
        &m95,
        "CREATE OR REPLACE FUNCTION forge_coding_reconciler_api.external_observation_checkpoint(",
        "fn",
    );
    let m95_sha = sha256_hex(&m95_body);
    let m95_pins = parse_verify_sha_table(&verify_m95);
    assert_eq!(
        &m95_sha,
        m95_pins.get(sig).expect("m95 verify pin"),
        "M95 external_observation_checkpoint prosrc drifted from verify-external-observation-checkpoint-disambiguation.sql"
    );

    // 4. Hardening invariant: every declared local variable uses the v_* prefix,
    //    no table alias collides with any local variable or parameter, and
    //    reversing the local rename reproduces M70 byte-for-byte.
    let declare_block = m95_body
        .split_once("DECLARE")
        .expect("DECLARE block")
        .1
        .split_once("BEGIN")
        .expect("BEGIN boundary")
        .0;
    let declared_locals: Vec<&str> = declare_block
        .split(';')
        .filter_map(|stmt| stmt.split_whitespace().next())
        .collect();
    assert_eq!(
        declared_locals,
        vec![
            "v_action",
            "v_workflow",
            "v_observation",
            "v_receipt",
            "v_observed_status",
            "v_outcome",
            "v_done",
            "v_root_correlation",
        ]
    );
    assert!(
        declared_locals.iter().all(|name| name.starts_with("v_")),
        "every local variable must carry the v_* prefix: {declared_locals:?}"
    );
    let params = ["p_id", "p_gen", "p_token", "p_result"];
    let table_aliases = ["g", "w", "s", "h", "v"];
    for alias in table_aliases {
        assert!(
            !declared_locals.contains(&alias) && !params.contains(&alias),
            "table alias `{alias}` collides with a local variable or parameter"
        );
    }

    let inverse_renames = [
        ("v_observed_status", "observed_status"),
        ("v_root_correlation", "root_correlation"),
        ("v_observation", "o"),
        ("v_workflow", "w"),
        ("v_outcome", "outcome"),
        ("v_receipt", "r"),
        ("v_action", "a"),
        ("v_done", "done"),
    ];
    let mut reconstructed = m95_body.clone();
    for (new_name, old_name) in inverse_renames {
        reconstructed = replace_ident_token(&reconstructed, new_name, old_name);
    }
    assert_eq!(
        reconstructed, m70_body,
        "reversing v_* local renames in M95 must reproduce M70 byte-for-byte"
    );
}

#[test]
fn m96_pins_the_stage_policy_binding_and_replaced_evidence_authority() {
    let dir = sql_dir();
    let apply = std::fs::read_to_string(dir.join("apply.sql")).unwrap();
    let verify = std::fs::read_to_string(dir.join("management/verify.sql")).unwrap();
    let migration =
        std::fs::read_to_string(dir.join("migrations/0096_stage_scoped_policy_binding.sql")).unwrap();
    let pin =
        std::fs::read_to_string(dir.join("management/verify-stage-scoped-policy-binding.sql")).unwrap();

    assert!(apply.find("migrations/0096_stage_scoped_policy_binding.sql").unwrap()
        > apply.find("migrations/0095_external_observation_checkpoint_disambiguation.sql").unwrap());
    assert!(apply.contains("VALUES(96,'stage_scoped_policy_binding')"));
    assert!(verify.contains("\\ir verify-stage-scoped-policy-binding.sql"));
    assert!(migration.contains("PRIMARY KEY (correlation_id, policy_scope)"));
    assert!(pin.contains("PRIMARY KEY (correlation_id, policy_scope)"));

    let pins = parse_verify_sha_table(&pin);
    for signature in [
        "forge_kernel.append_stage1_evidence(uuid,bigint,bigint,uuid,text,text,text,uuid[],text,text,text,text,text,text,text,text,text,bytea,timestamptz)",
        "forge_kernel.resolve_stage1_evidence(text,text,uuid,text,text,text,text)",
        "forge_kernel.resolve_stage1_evidence_for_orchestration(text,text,uuid,text,text,text)",
    ] {
        let (name, _) = signature.split_once('(').unwrap();
        let body = extract_dollar_quoted_body(
            &migration,
            &format!("CREATE OR REPLACE FUNCTION {name}("),
            "fn",
        );
        assert!(body.contains("forge_kernel.orchestration_stage_policy_bindings"));
        assert_eq!(pins.get(signature), Some(&sha256_hex(&body)));
    }
}
