use super::*;

#[test]
fn payload_validators() {
    let submitted = validate_submit_plan(&json!({
        "project_alias": "homelab", "base_revision": "a".repeat(40), "plan": "Title\nbody",
    }))
    .unwrap();
    assert_eq!(submitted["reviewer_profile"], json!("codex-primary"));
    assert!(validate_submit_plan(&json!({
        "project_alias": "homelab", "base_revision": "a".repeat(40),
        "plan": "x", "reviewer_profile": "muse-primary",
    }))
    .is_err());
    let published = validate_publish_result(&json!({
        "chunks": ["hello ", "world"], "summary": "done",
    }))
    .unwrap();
    assert_eq!(published["content"], json!("hello world"));
    assert!(validate_publish_result(&json!({"chunks": []})).is_err());
    assert!(validate_progress(&json!({"summary": "working"})).is_ok());
    assert!(validate_progress(&json!({"summary": "bad\u{1}text"})).is_err());
    // Chunking splits on UTF-8 boundaries at 16 KiB.
    let big = "é".repeat(9000);
    let chunks = chunk_content(&big).unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks.concat(), big);
    assert_eq!(result_manifest("abc").unwrap()["chunk_count"], json!(1));
}

#[test]
fn config_parse_and_enabled_refusal() {
    let raw = json!({
        "worker_id": "muse-intake-1", "owner": "homelab",
        "database": {"host": "/run/db", "port": 5432, "name": "forge", "user": "muse"},
        "profiles": {"muse-primary": {"backend": "muse", "model": "not-configured", "modes": ["plan"]}},
        "projects": {"homelab": null},
    });
    let config = parse_intake_config(&raw).unwrap();
    assert!(!config.enabled);
    assert!(config.advertised_profiles().is_empty());
    let mut enabled = raw.clone();
    enabled["enabled"] = json!(true);
    assert!(parse_intake_config(&enabled).is_err());
    assert!(load_intake_config().is_err());
    assert!(policy_digest().is_err());
}
