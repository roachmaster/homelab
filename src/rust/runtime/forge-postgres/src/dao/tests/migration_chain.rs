//! Offline cryptographic checks for the historical SQL migration chain
//! (`0028`, `0029`, `0031`, `0056`, `0059`, `0093`) and their management verifiers.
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
