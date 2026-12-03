//! An alias cannot silently move across connection profiles.

use super::super::configured_resource;

#[test]
fn policy_lookup_requires_a_declared_alias_and_profile() {
    let policy = configured_resource("agent_labels", "agent_store").unwrap();
    assert_eq!(policy.deleted_at.as_deref(), Some("\"deleted_at\""));
    assert_eq!(policy.fields, ["label"]);
    assert!(configured_resource("coding_tasks", "agent_store").is_err());
    assert!(configured_resource("agent_labels", "operations").is_err());
}
