//! Agent branch input validation and value mapping.

use super::*;
use serde_json::json;

fn row() -> Value {
    json!({
        "owner_id": "roachmaster",
        "project_alias": "homelab",
        "agent_profile": "muse-db-primary",
        "branch_name": "feature/muse",
        "branch_scope": "branch/main",
        "head_commit_sha": "0123456789abcdef0123456789abcdef01234567",
        "fetched_main_sha": null,
        "fetched_main_at": null,
        "sync_status": "synced_with_main",
        "conflict_paths": ["src/a.rs"],
        "cache_status": "hit_branch",
        "cache_updated_at": "2026-11-27T05:00:00.000000Z",
        "last_task_id": "11111111-1111-1111-1111-111111111111",
        "last_correlation_id": null,
        "updated_at": "2026-11-27T05:00:00.000000Z",
        "reservation_status": "active",
        "active_scope_kind": "native_workflow",
        "active_scope_id": "22222222-2222-2222-2222-222222222222",
        "active_root_task_id": "33333333-3333-3333-3333-333333333333",
        "active_task_id": "44444444-4444-4444-4444-444444444444",
        "active_review_id": null,
        "active_publication_id": null,
        "active_candidate_commit": null,
        "active_pr_url": null,
        "reservation_epoch": 3,
        "reserved_at": "2026-11-27T04:59:00.000000Z",
        "released_at": null,
        "release_reason": null,
        "reservation_blocker": null
    })
}

#[test]
fn agent_branch_decodes() {
    let branch = AgentBranch::from_json(row()).unwrap();
    assert_eq!(branch.branch_name, "feature/muse");
    assert_eq!(branch.conflict_paths, vec!["src/a.rs".to_string()]);
    assert_eq!(branch.reservation_epoch, 3);
    assert_eq!(branch.active_review_id, None);
}

#[test]
fn agent_branch_missing_field_is_protocol() {
    let mut bad = row();
    bad.as_object_mut().unwrap().remove("branch_name");
    assert!(matches!(
        AgentBranch::from_json(bad),
        Err(AdapterError::Protocol(_))
    ));
}
