use super::*;

#[test]
fn authority_paths_and_legacy_fallback() {
    assert!(content_policy_path(
        "src/resources/deploy/mission-control/agent-runner/work_identity_store.py",
        |_| false
    ));
    assert!(content_policy_path("src/other.py", |path| path == "src/other.py"));
    assert!(!content_policy_path("src/other.py", |_| false));
    assert!(is_identity_protocol("content-v2"));
    assert!(!is_identity_protocol("content-v3"));
}
