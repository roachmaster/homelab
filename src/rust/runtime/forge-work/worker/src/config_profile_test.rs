use super::*;

#[test]
fn slugs_and_default_branches() {
    assert_eq!(
        default_agent_branch("codex-author").unwrap(),
        "forge/agent/codex-author"
    );
    assert_eq!(
        default_agent_branch("muse-db-primary").unwrap(),
        "forge/agent/muse-db-primary"
    );
    assert_eq!(
        canonical_profile_slug("Agy_Primary").unwrap(),
        "agy_primary"
    );
}

#[test]
fn profile_branch_ownership() {
    // The owned feature branch is accepted for its own profile.
    let profile = WorkerProfile::new(
        "muse-db-primary".to_string(),
        "muse".to_string(),
        "m".to_string(),
        vec!["plan".to_string()],
        None,
        vec![],
        Some("feature/muse".to_string()),
    )
    .unwrap();
    assert_eq!(profile.branch, "feature/muse");
    assert!(!profile.execution_enabled); // muse defaults off
                                         // Another agent's feature branch is refused.
    assert!(WorkerProfile::new(
        "muse-db-primary".to_string(),
        "muse".to_string(),
        "m".to_string(),
        vec!["plan".to_string()],
        None,
        vec![],
        Some("feature/codex".to_string()),
    )
    .is_err());
    // main and forge/task-* are never persistent branches.
    assert!(validate_persistent_branch("main", true).is_err());
    assert!(validate_persistent_branch("forge/task-abc", true).is_err());
    assert!(validate_persistent_branch("random/topic", false).is_err());
}
