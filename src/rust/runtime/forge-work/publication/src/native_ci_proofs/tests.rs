use super::pass_proof::{is_hex, is_int};
use super::*;
use crate::native_ci_postfix::ReprepareProofPort;
use crate::publication::durable_files::{durable_json, effective_uid};
use crate::publication::trusted_delivery::{legacy_native_action_id, native_action_id};
use crate::publication::verifier_parity::RustAstPort;
use uuid::Uuid;

const HISTORICAL_HELPER: &str = include_str!("../../tests/fixtures/legacy_ci_policy.txt");

#[test]
fn config_validation() {
    assert!(NativeCiProofConfig::new(PathBuf::from("/srv/state"), 1000).is_ok());
    assert!(NativeCiProofConfig::new(PathBuf::from("relative"), 1000).is_err());
    assert!(NativeCiProofConfig::new(PathBuf::from("/srv/../state"), 1000).is_err());
    assert!(NativePostfixProofConfig::new(
        PathBuf::from("/etc/pub.json"),
        PathBuf::from("/srv/state"),
        1000,
        PathBuf::from("/srv/results"),
    )
    .is_ok());
    assert!(NativePostfixProofConfig::new(
        PathBuf::from("pub.json"),
        PathBuf::from("/srv/state"),
        1000,
        PathBuf::from("/srv/results"),
    )
    .is_err());
    assert!(NativePostfixPassConfig::new(
        PathBuf::from("/srv/state"),
        PathBuf::from("/srv/spool"),
        PathBuf::from("/srv/results"),
        1000,
    )
    .is_ok());
    assert!(NativePostfixPassConfig::new(
        PathBuf::from("/srv/state"),
        PathBuf::from("/srv/../spool"),
        PathBuf::from("/srv/results"),
        1000,
    )
    .is_err());
}

#[test]
fn scalar_helpers() {
    assert!(is_int(&json!(3)));
    assert!(!is_int(&json!(true)));
    assert!(!is_int(&json!(1.5)));
    assert!(is_hex(&"a".repeat(40), 40));
    assert!(!is_hex(&"A".repeat(40), 40));
    assert!(!is_hex(&"a".repeat(39), 40));
    assert!(present(&json!({"finish_token": "x"}), "finish_token"));
    assert!(!present(&json!({"finish_token": null}), "finish_token"));
    assert!(!present(&json!({}), "finish_token"));
}

#[test]
fn helper_analysis_normalizes_the_selector_and_retains_policy_changes() {
    let old_path = "/opt/forge-ci/old/pipeline.json";
    let new_path = "/opt/forge-ci/new/pipeline.json";
    let old = format!("CONFIG = Path('{old_path}')\n{HISTORICAL_HELPER}");
    let new = format!("CONFIG = Path('{new_path}')\n{HISTORICAL_HELPER}");
    let old = analyze_helper(old.as_bytes(), &RustAstPort).unwrap();
    let new = analyze_helper(new.as_bytes(), &RustAstPort).unwrap();
    assert_eq!(old.config_path, Path::new(old_path));
    assert_eq!(new.config_path, Path::new(new_path));
    assert_eq!(old.normalized, new.normalized);

    let changed_policy =
        HISTORICAL_HELPER.replace(&format!("            '{}',\n", M38_PATHS[0]), "");
    let changed = format!("CONFIG = Path('{new_path}')\n{changed_policy}");
    let changed = analyze_helper(changed.as_bytes(), &RustAstPort).unwrap();
    assert_ne!(old.normalized, changed.normalized);
    assert!(old
        .policy
        .profile_protects(M38_PATHS[0], EVENT_PROFILE)
        .unwrap());
    assert!(!changed
        .policy
        .profile_protects(M38_PATHS[0], EVENT_PROFILE)
        .unwrap());
    assert!(changed
        .policy
        .profile_protects(M38_PATHS[1], EVENT_PROFILE)
        .unwrap());
}

#[test]
fn helper_policy_enforces_profile_path_sets_and_common_gate_files() {
    let source = format!("CONFIG = Path('/opt/forge-ci/pipeline.json')\n{HISTORICAL_HELPER}");
    let helper = analyze_helper(source.as_bytes(), &RustAstPort).unwrap();
    for (path, legacy, scoped, event) in [
        (".github/workflows/check.yml", true, true, true),
        (
            "src/rust/kernel/forge-core/tests/contracts.rs",
            true,
            true,
            true,
        ),
        ("src/rust/kernel/forge-core/Cargo.toml", true, true, true),
        (
            "src/resources/deploy/mission-control/agent-runner/work_delivery_ops.py",
            false,
            true,
            true,
        ),
        (
            "src/resources/deploy/mission-control/sql/migrations/0041_branch.sql",
            false,
            false,
            true,
        ),
        (M38_PATHS[0], false, false, true),
        ("src/rust/kernel/forge-core/src/lib.rs", false, false, false),
    ] {
        for (profile, expected) in [
            ("forge-sdlc-jenkins-v1", legacy),
            ("forge-sdlc-jenkins-v2", scoped),
            (EVENT_PROFILE, event),
        ] {
            assert_eq!(
                helper.policy.profile_protects(path, profile).unwrap(),
                expected,
                "{profile} {path}"
            );
        }
    }
}

#[test]
fn helper_analysis_rejects_ambiguous_or_invalid_selector_declarations() {
    for (declarations, expected) in [
        ("", "Incomplete verifier policy proof"),
        (
            "CONFIG = Path('relative/pipeline.json')\n",
            "Incomplete verifier policy proof",
        ),
        (
            "CONFIG = Path('/opt/forge-ci/../pipeline.json')\n",
            "Incomplete verifier policy proof",
        ),
        (
            "CONFIG = '/opt/forge-ci/pipeline.json'\n",
            "Unexpected immutable verifier selector",
        ),
        (
            "CONFIG = Path('/opt/forge-ci/pipeline.json', '/other')\n",
            "Unexpected immutable verifier selector",
        ),
        (
            "CONFIG = Path('/opt/first.json')\nCONFIG = Path('/opt/second.json')\n",
            "Unexpected immutable verifier selector",
        ),
        (
            "CONFIG = Path('/opt/first.json')\nV2_PROTECTED_PATHS = frozenset({42})\n",
            "Unexpected verifier V2 policy",
        ),
    ] {
        let source = format!("{declarations}{HISTORICAL_HELPER}");
        assert_eq!(
            analyze_helper(source.as_bytes(), &RustAstPort).err(),
            Some(store(expected)),
            "{declarations:?}"
        );
    }
}

#[test]
fn helper_policy_rejects_unsupported_expressions_when_evaluated() {
    let source = b"CONFIG = Path('/opt/forge-ci/pipeline.json')
def protected_gate_path(path):
    return path.endswith('.rs')
def profile_protected_gate_path(path, profile):
    return protected_gate_path(path)
";
    let helper = analyze_helper(source, &RustAstPort).unwrap();
    assert_eq!(
        helper
            .policy
            .profile_protects("src/lib.rs", EVENT_PROFILE)
            .err(),
        Some(store("Unsupported verifier policy method"))
    );
}

#[test]
fn helper_policy_bounds_profile_sets_and_signed_subscripts() {
    for (expression, expected) in [
        (
            "profile in {SCOPED_PROFILE, other}",
            "Unsupported verifier policy set",
        ),
        (
            "path.rsplit('/', 1)[-3] == 'Makefile'",
            "Verifier policy subscript out of range",
        ),
        (
            "path.rsplit('/', 1)[-(1 + 1)] == 'Makefile'",
            "Verifier policy subscript index",
        ),
    ] {
        let source = format!(
            "CONFIG = Path('/opt/forge-ci/pipeline.json')\n\
             def protected_gate_path(path):\n    return False\n\
             def profile_protected_gate_path(path, profile):\n    return {expression}\n"
        );
        let helper = analyze_helper(source.as_bytes(), &RustAstPort).unwrap();
        assert_eq!(
            helper
                .policy
                .profile_protects("src/Makefile", EVENT_PROFILE),
            Err(store(expected)),
            "{expression}"
        );
    }
}

#[test]
fn gate_manifest_binds_protected_bytes_helper_and_branch_scope() {
    let mut files = BTreeMap::from([
        (
            "Makefile".to_string(),
            json!({"sha256": "1".repeat(64), "executable": false}),
        ),
        (
            "Cargo.lock".to_string(),
            json!({"sha256": "2".repeat(64), "executable": false}),
        ),
    ]);
    let reviewed = gate_manifest_for(&files, OLD_HELPER, "detached").unwrap();
    assert!(is_hex(&reviewed, 64));
    assert_eq!(
        gate_manifest_for(&files, OLD_HELPER, "detached").unwrap(),
        reviewed
    );
    assert_ne!(
        gate_manifest_for(&files, OLD_HELPER, "main").unwrap(),
        reviewed
    );
    assert_ne!(
        gate_manifest_for(&files, &"3".repeat(64), "detached").unwrap(),
        reviewed
    );
    files.get_mut("Makefile").unwrap()["sha256"] = json!("4".repeat(64));
    assert_ne!(
        gate_manifest_for(&files, OLD_HELPER, "detached").unwrap(),
        reviewed
    );
    assert!(gate_manifest_for(&files, OLD_HELPER, "not a valid scope").is_err());
}

struct StoppedProofFixture {
    root: PathBuf,
    task: Value,
    review: Value,
    workflow: Value,
    action: String,
    index: Value,
    binding: Value,
    cancel: Value,
}

impl StoppedProofFixture {
    fn new(version: &str, legacy_id: bool) -> Self {
        let root = std::env::temp_dir().join(format!("forge-stopped-proof-{}", Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let workflow = json!({"workflow_id": "349a1066-bab7-4acf-b557-a93a65e86326"});
        let task = json!({
            "id": "task",
            "owner_id": "operator",
            "project_alias": "lab",
            "latest_attempt_id": "attempt",
            "correlation_id": "correlation",
        });
        let review = json!({
            "review_id": "review",
            "candidate_commit": "a".repeat(40),
            "verification": {"integration_base": "b".repeat(40)},
        });
        let manifest = "c".repeat(64);
        let scope = json!({
            "owner_id": task["owner_id"],
            "project_alias": task["project_alias"],
            "task_id": task["id"],
            "attempt_id": task["latest_attempt_id"],
            "review_id": review["review_id"],
            "workflow_id": workflow["workflow_id"],
            "correlation_id": task["correlation_id"],
        });
        let mut identity = scope.clone();
        identity["candidate_commit"] = review["candidate_commit"].clone();
        identity["candidate_tree"] = json!("d".repeat(40));
        identity["native_gate_manifest_sha256"] = json!(manifest);
        let action = if legacy_id {
            legacy_native_action_id(version, &identity)
        } else {
            native_action_id(version, &identity)
        }
        .unwrap();
        let mut request = scope.clone();
        request["candidate_commit"] = identity["candidate_commit"].clone();
        request["candidate_tree"] = identity["candidate_tree"].clone();
        request["action_id"] = json!(action);
        request["prepare_action_id"] =
            json!(
                Uuid::new_v5(&Uuid::parse_str(&action).unwrap(), b"candidate-bundle").to_string()
            );
        request["integration_base"] = review["verification"]["integration_base"].clone();
        let index = json!({"version": version, "action_id": action});
        let binding = json!({
            "version": version,
            "request": request,
            "scope": scope,
            "native_gate_manifest_sha256": manifest,
        });
        let cancel = json!({
            "status": "cancelled",
            "receipt": {"provider": "jenkins", "target_action_id": action, "process_started": false},
        });
        Self {
            root,
            task,
            review,
            workflow,
            action,
            index,
            binding,
            cancel,
        }
    }

    fn index_path(&self) -> PathBuf {
        self.root.join("reviews/review.json")
    }

    fn action_path(&self, filename: &str) -> PathBuf {
        self.root.join("actions").join(&self.action).join(filename)
    }

    fn write(&self) {
        for (path, record) in [
            (self.index_path(), &self.index),
            (self.action_path("native-binding.json"), &self.binding),
            (self.action_path("cancel-observation.json"), &self.cancel),
        ] {
            durable_json(&path, record, 0o600).unwrap();
        }
    }

    fn acquire(&self) -> Result<Value, WorkError> {
        let config = NativeCiProofConfig::new(self.root.clone(), effective_uid()).unwrap();
        NativeCiStoppedProof::new(config).acquire(&self.task, &self.review, &self.workflow)
    }
}

impl Drop for StoppedProofFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn stopped_proof_corroborates_bound_evidence_for_frozen_action_ids() {
    for version in ["forge-native-jenkins-v2", NATIVE_VERSION] {
        for legacy_id in [true, false] {
            let evidence = StoppedProofFixture::new(version, legacy_id);
            evidence.write();
            let proof = evidence.acquire().unwrap();
            let digest = |path| sha256_of(&std::fs::read(path).unwrap());
            assert_eq!(
                proof,
                json!({
                    "action_id": evidence.action,
                    "index_sha256": digest(evidence.index_path()),
                    "binding_sha256": digest(evidence.action_path("native-binding.json")),
                    "cancel_sha256": digest(evidence.action_path("cancel-observation.json")),
                    "process_started": false,
                })
            );
        }
    }
}

#[test]
fn stopped_proof_requires_reconciliation_for_stale_or_incomplete_evidence() {
    for (record, field, replacement) in [
        ("index", "/version", json!("unknown")),
        ("index", "/action_id", json!("not-an-action")),
        ("binding", "/scope/owner_id", json!("different-owner")),
        ("binding", "/request/review_id", json!("different-review")),
        (
            "binding",
            "/request/candidate_commit",
            json!("e".repeat(40)),
        ),
        (
            "binding",
            "/request/prepare_action_id",
            json!("different-prepare"),
        ),
        (
            "binding",
            "/request/integration_base",
            json!("f".repeat(40)),
        ),
        ("cancel", "/status", json!("pending")),
        ("cancel", "/receipt/provider", json!("other")),
        (
            "cancel",
            "/receipt/target_action_id",
            json!("different-action"),
        ),
        ("cancel", "/receipt/process_started", json!(true)),
        ("cancel", "/receipt/process_started", Value::Null),
    ] {
        let mut evidence = StoppedProofFixture::new(NATIVE_VERSION, false);
        let target = match record {
            "index" => &mut evidence.index,
            "binding" => &mut evidence.binding,
            "cancel" => &mut evidence.cancel,
            _ => unreachable!(),
        };
        *target.pointer_mut(field).unwrap() = replacement;
        evidence.write();
        assert_eq!(
            evidence.acquire(),
            Err(WorkError::rejected(409, "reconcile_required")),
            "{record}{field}"
        );
    }
}

#[test]
fn stopped_proof_refuses_existing_jenkins_submission_and_unreadable_evidence() {
    let evidence = StoppedProofFixture::new(NATIVE_VERSION, false);
    evidence.write();
    durable_json(&evidence.action_path("jenkins.json"), &json!({}), 0o600).unwrap();
    assert_eq!(
        evidence.acquire(),
        Err(WorkError::rejected(409, "reconcile_required"))
    );

    std::fs::remove_file(evidence.action_path("cancel-observation.json")).unwrap();
    assert_eq!(evidence.acquire(), Err(store("Unsafe delivery file")));
}

#[test]
fn postfix_proof_validates_index_binding_observation_journal_and_publication() {
    use crate::native_ci_postfix::PostfixProofPort;
    let uid = effective_uid();
    let root = std::env::temp_dir().join(format!("forge-postfix-proof-{}", Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let state_root = root.join("state");
    let root_results = root.join("root-results");
    let pub_path = root.join("pub.json");
    let delivery_path = root.join("delivery.json");
    std::fs::create_dir_all(&state_root).unwrap();
    std::fs::create_dir_all(&root_results).unwrap();

    let cfg = NativePostfixProofConfig::new(
        pub_path.clone(),
        state_root.clone(),
        uid,
        root_results.clone(),
    )
    .unwrap();
    let port = NativePostfixProof::new(cfg, ActivePublicationSelector::default());
    let cmd = crate::native_ci_postfix::NativeCiPostfix {
        project_alias: "homelab".into(),
        task_id: Uuid::parse_str("11111111-1111-4111-8111-111111111111").unwrap(),
        expected_revision: 1,
        review_id: Uuid::parse_str("22222222-2222-4222-8222-222222222222").unwrap(),
        reconciliation_receipt_id: Uuid::parse_str("66666666-6666-4666-8666-666666666666").unwrap(),
        event_id: Uuid::parse_str("77777777-7777-4777-8777-777777777777").unwrap(),
        deployed_fix_revision: "e".repeat(40),
        new_helper_sha256: "d".repeat(64),
        idempotency_key: "postfix-key".into(),
        note: "note".into(),
    };
    let workflow = json!({"workflow_id": "33333333-3333-4333-8333-333333333333"});
    let task = json!({
        "id": "11111111-1111-4111-8111-111111111111",
        "owner_id": "operator",
        "project_alias": "homelab",
        "latest_attempt_id": "44444444-4444-4444-8444-444444444444",
        "correlation_id": "55555555-5555-4555-8555-555555555555",
    });
    let cand = "a".repeat(40);
    let base = "b".repeat(40);
    let tree = "c".repeat(40);
    let gate = "9".repeat(64);
    let scope = json!({
        "owner_id": task["owner_id"],
        "project_alias": task["project_alias"],
        "task_id": task["id"],
        "attempt_id": task["latest_attempt_id"],
        "review_id": "22222222-2222-4222-8222-222222222222",
        "workflow_id": workflow["workflow_id"],
        "correlation_id": task["correlation_id"],
    });
    let mut id_input = scope.clone();
    id_input["candidate_commit"] = json!(cand);
    id_input["candidate_tree"] = json!(tree);
    id_input["native_gate_manifest_sha256"] = json!(gate);
    let action_ids =
        crate::publication::trusted_delivery::native_action_ids(NATIVE_VERSION, &id_input).unwrap();
    let action = action_ids[0].clone();

    let mut review = json!({
        "review_id": "22222222-2222-4222-8222-222222222222",
        "candidate_commit": cand,
        "gate_manifest_sha256": gate,
        "verification": {
            "integration_base": base,
            "delivery_failure": {
                "tested_candidate": cand,
                "current_main": base,
                "build": {
                    "provider": "jenkins",
                    "job": "homelab",
                    "action_id": action,
                    "queue_id": 7,
                    "build_number": 9,
                }
            }
        },
        "finish_receipt": {"outcome": {"retry_observation": {"stage_evidence_digest": ""}}}
    });

    let index_path = state_root.join("native-ci/reviews/22222222-2222-4222-8222-222222222222.json");
    // Bad index keys/version -> Err
    durable_json(
        &index_path,
        &json!({"version": "bad", "action_id": action}),
        0o600,
    )
    .unwrap();
    assert!(port.acquire(&cmd, &task, &review, &workflow).is_err());

    durable_json(
        &index_path,
        &json!({"version": NATIVE_VERSION, "action_id": action}),
        0o600,
    )
    .unwrap();
    let dir = state_root.join("native-ci/actions").join(&action);
    let mut old_req = scope.clone();
    old_req["action_id"] = json!(action);
    old_req["prepare_action_id"] =
        json!(Uuid::new_v5(&Uuid::parse_str(&action).unwrap(), b"candidate-bundle").to_string());
    old_req["candidate_commit"] = json!(cand);
    old_req["candidate_tree"] = json!(tree);
    old_req["integration_base"] = json!(base);
    old_req["workflow_id"] = workflow["workflow_id"].clone();
    old_req["gate_manifest_sha256"] = json!(gate);
    old_req["verification_profile"] = json!(EVENT_PROFILE);
    old_req["correlation_id"] = task["correlation_id"].clone();
    old_req["branch_scope"] = json!("branch/feature-agy");

    // Binding mismatch on verifier_sha256
    durable_json(
        &dir.join("native-binding.json"),
        &json!({
            "version": NATIVE_VERSION,
            "scope": scope,
            "request": old_req,
            "native_gate_manifest_sha256": gate,
            "verifier_sha256": "0".repeat(64),
        }),
        0o600,
    )
    .unwrap();
    assert!(port.acquire(&cmd, &task, &review, &workflow).is_err());

    // Valid binding with OLD_HELPER -> reaches observation/root check
    durable_json(
        &dir.join("native-binding.json"),
        &json!({
            "version": NATIVE_VERSION,
            "scope": scope,
            "request": old_req,
            "native_gate_manifest_sha256": gate,
            "verifier_sha256": OLD_HELPER,
        }),
        0o600,
    )
    .unwrap();
    let root_doc = json!({
        "status": "failed",
        "cleanup_confirmed": true,
        "failure": "verification_unavailable",
        "checks": [],
        "action_id": action,
        "workflow_id": workflow["workflow_id"],
        "candidate_commit": cand,
        "candidate_tree": tree,
        "gate_manifest_sha256": gate,
        "verification_profile": EVENT_PROFILE,
        "correlation_id": task["correlation_id"],
        "expected_main": base,
        "branch_scope": "branch/feature-agy",
        "log_sha256": sha256_of(b""),
    });
    let root_bytes = serde_json::to_vec(&root_doc).unwrap();
    std::fs::write(root_results.join(format!("{action}.json")), &root_bytes).unwrap();
    let digest = sha256_of(&root_bytes);
    review["finish_receipt"]["outcome"]["retry_observation"]["stage_evidence_digest"] =
        json!(digest);

    // Bad observation -> Err
    durable_json(
        &dir.join("observation.json"),
        &json!({"status": "passed"}),
        0o600,
    )
    .unwrap();
    assert!(port.acquire(&cmd, &task, &review, &workflow).is_err());

    // Good observation, bad jenkins journal -> Err
    durable_json(
        &dir.join("observation.json"),
        &json!({
            "status": "failed",
            "receipt": {
                "provider": "jenkins",
                "job": "homelab",
                "action_id": action,
                "queue_id": 7,
                "build_number": 9,
                "check_receipt_sha256": digest,
                "cleanup_confirmed": true,
                "failure": "verification_unavailable",
            }
        }),
        0o600,
    )
    .unwrap();
    durable_json(
        &dir.join("jenkins.json"),
        &json!({"post_started": false}),
        0o600,
    )
    .unwrap();
    assert!(port.acquire(&cmd, &task, &review, &workflow).is_err());

    // Good jenkins journal -> reaches selector (no live service -> Err)
    durable_json(
        &dir.join("jenkins.json"),
        &json!({"post_started": true, "queue_id": 7}),
        0o600,
    )
    .unwrap();
    durable_json(&pub_path, &json!({"hosted_provider": "jenkins"}), 0o600).unwrap();
    durable_json(&delivery_path, &json!({}), 0o600).unwrap();
    assert!(port.acquire(&cmd, &task, &review, &workflow).is_err());

    let _ = std::fs::remove_dir_all(&root);
}
