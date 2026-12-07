use std::path::PathBuf;

use super::*;

#[test]
fn branch_scopes_derive_and_validate() {
    let commit = "a".repeat(40);
    let other = "b".repeat(40);
    assert_eq!(derive_branch_scope(&commit, &commit, None).unwrap(), "main");
    assert_eq!(
        derive_branch_scope(&commit, &other, None).unwrap(),
        "detached"
    );
    let synchronized = derive_branch_scope(&commit, &commit, Some("feature/codex")).unwrap();
    assert_eq!(
        synchronized,
        format!("branch/{}", canonical_branch_slug("feature/codex").unwrap())
    );
    assert_eq!(
        validate_branch_scope(&synchronized, &commit, &commit).unwrap(),
        synchronized
    );
    let scope = derive_branch_scope(&commit, &other, Some("feature/Portal-Work")).unwrap();
    assert!(scope.starts_with("branch/feature-portal-work-"));
    assert_eq!(
        validate_branch_scope(&scope, &commit, &other).unwrap(),
        scope
    );
    assert!(validate_branch_scope("main", &commit, &other).is_err());
    assert!(validate_branch_name("bad..name").is_err());
    assert!(validate_branch_name("ok/name-1").is_ok());
}

#[test]
fn native_action_ids_carry_both_derivations() {
    let identity = json!({
        "owner_id": "leonardo",
        "project_alias": "homelab",
        "task_id": "t1",
        "attempt_id": "a1",
        "review_id": "r1",
        "workflow_id": "123e4567-e89b-12d3-a456-426614174000",
        "correlation_id": "c1",
        "candidate_commit": "a".repeat(40),
        "candidate_tree": "b".repeat(40),
        "native_gate_manifest_sha256": "c".repeat(64),
    });
    let ids = native_action_ids("forge-native-v1", &identity).unwrap();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    // Deterministic across calls.
    assert_eq!(
        native_action_id("forge-native-v1", &identity).unwrap(),
        ids[1]
    );
}

#[test]
fn config_parse_rejects_scope_drift() {
    let raw = json!({
        "owner": "leonardo",
        "worker_id": "delivery-1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "roachmaster/homelab", "canonical_repo": "/srv/homelab"}},
        "state_root": "/srv/state",
        "spool_root": "/srv/spool",
        "results_root": "/srv/results",
        "github_config_dir": "/srv/gh",
        "jenkins_binary": "/srv/bin/forge-ci-common",
        "jenkins_binary_sha256": "a".repeat(64),
        "jenkins_config": "/srv/jenkins.json",
        "verifier": "/srv/verify.py",
    });
    let config = DeliveryConfig::parse(&raw).unwrap();
    assert_eq!(config.verification_profile, LEGACY_PROFILE);
    let mut native = raw.clone();
    native["verification_profile"] = json!(forge_ci_common::native_policy::NATIVE_PROFILE);
    assert!(DeliveryConfig::parse(&native).is_err());
    native["policy_path"] = json!("/srv/native/policy.json");
    native["policy_sha256"] = json!(forge_ci_common::native_policy::native_policy_sha256());
    native["verifier_sha256"] = json!("b".repeat(64));
    let selected = DeliveryConfig::parse(&native).unwrap();
    assert_eq!(
        selected.policy_path,
        Some(PathBuf::from("/srv/native/policy.json"))
    );
    native["policy_path"] = json!("relative.json");
    assert!(DeliveryConfig::parse(&native).is_err());

    let mut drifted = raw.clone();
    drifted["database"]["user"] = json!("forge_coding_worker");
    assert!(DeliveryConfig::parse(&drifted).is_err());
}

#[test]
fn source_rejection_result_is_bounded_and_typed() {
    let rejected = SourceArtifactRejected::new(
        &"a".repeat(40),
        &"b".repeat(40),
        &"c".repeat(40),
        vec![("secret.pem".to_string(), "private_key_artifact".to_string())],
        1,
    )
    .unwrap();
    let result = rejected.result();
    assert_eq!(result["status"], json!("failed"));
    assert_eq!(
        result["receipt"]["reason"],
        json!("source_artifact_rejected")
    );
    assert!(SourceArtifactRejected::new(
        &"a".repeat(40),
        &"b".repeat(40),
        &"c".repeat(40),
        vec![("x".to_string(), "bogus_code".to_string())],
        1,
    )
    .is_err());
}

#[test]
fn delivery_config_accepts_loopback_ci_service_and_rejects_bad_endpoints() {
    let raw = json!({
        "owner": "lrocha",
        "worker_id": "worker-1",
        "database": {
            "host": "/var/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_reconciler"
        },
        "projects": {
            "homelab": {
                "repository": "roachmaster/homelab",
                "canonical_repo": "/srv/homelab"
            }
        },
        "state_root": "/srv/state",
        "spool_root": "/srv/spool",
        "results_root": "/srv/results",
        "github_config_dir": "/srv/gh",
        "verifier": "/usr/local/libexec/forge-native-ci-check",
        "verification_profile": "forge-sdlc-jenkins-v4",
        "policy_path": "/srv/native/policy.json",
        "policy_sha256": "b".repeat(64),
        "verifier_sha256": "c".repeat(64),
        "ci_service": {
            "endpoint": "http://127.0.0.1:8792/",
            "token_file": "/etc/homelab-forge/ci-service/token"
        }
    });
    let parsed = DeliveryConfig::parse(&raw)
        .expect("ci_service config should parse without legacy jenkins fields");
    let svc = parsed.ci_service.expect("ci_service present");
    assert_eq!(svc.endpoint, "http://127.0.0.1:8792");
    assert_eq!(
        svc.token_file,
        PathBuf::from("/etc/homelab-forge/ci-service/token")
    );

    let mut non_loopback = raw.clone();
    non_loopback["ci_service"]["endpoint"] = json!("http://0.0.0.0:8792");
    assert!(DeliveryConfig::parse(&non_loopback).is_err());

    let mut rel_token = raw.clone();
    rel_token["ci_service"]["token_file"] = json!("relative/token");
    assert!(DeliveryConfig::parse(&rel_token).is_err());

    let mut missing_both = raw;
    missing_both.as_object_mut().unwrap().remove("ci_service");
    assert!(
        DeliveryConfig::parse(&missing_both).is_err(),
        "jenkins_binary/jenkins_config stay required when ci_service is absent"
    );

    let client = CiServiceClient::new(svc);
    let bad_gate = client.submit(&json!({
        "FORGE_ACTION_ID": "00000000-0000-4000-8000-000000000001",
        "FORGE_GATE_MANIFEST": "missing-colon",
    }));
    assert!(matches!(bad_gate, Err(DeliveryError::Value(_))));
}
