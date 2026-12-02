use super::*;

#[test]
fn slugs_and_scopes() {
    assert_eq!(
        crate::config_profile::canonical_profile_slug("Muse-Primary").unwrap(),
        "muse-primary"
    );
    let slug = canonical_branch_slug("feature/muse").unwrap();
    assert!(slug.starts_with("feature-muse-"));
    assert_eq!(slug.len(), "feature-muse-".len() + 16);
    assert_eq!(branch_scope_for_branch("main").unwrap(), "main");
    assert!(branch_scope_for_branch("feature/muse")
        .unwrap()
        .starts_with("branch/feature-muse-"));
    assert!(validate_branch_policy("ephemeral-task-v1").is_ok());
    assert!(validate_branch_policy("other").is_err());
}

#[test]
fn policy_rejects_duplicate_branches() {
    let mut profiles = BTreeMap::new();
    profiles.insert("a-primary".to_string(), "forge/agent/same".to_string());
    profiles.insert("b-primary".to_string(), "forge/agent/same".to_string());
    assert!(AgentBranchPolicy::new(
        PERSISTENT_BRANCH_POLICY,
        profiles,
        BTreeMap::new(),
        HashSet::new()
    )
    .is_err());
    let mut profiles = BTreeMap::new();
    profiles.insert("muse-primary".to_string(), "feature/muse".to_string());
    let policy = AgentBranchPolicy::new(
        PERSISTENT_BRANCH_POLICY,
        profiles,
        BTreeMap::new(),
        HashSet::new(),
    )
    .unwrap();
    assert_eq!(
        policy
            .resolve_branch("homelab", "muse-primary", false)
            .unwrap(),
        "feature/muse"
    );
    assert_eq!(
        policy
            .resolve_branch("homelab", "codex-primary", false)
            .unwrap(),
        "forge/agent/codex-primary"
    );
}
