//! Candidate evidence validation and guarded file reads.

use super::*;
use std::os::unix::fs::PermissionsExt;

fn lease() -> Lease {
    Lease {
        task_id: "11111111-1111-1111-1111-111111111111".to_string(),
        project_alias: "homelab".to_string(),
        base_revision: "a".repeat(40),
        mode: "implement".to_string(),
        agent_profile: "codex-author".to_string(),
        prompt: "do it".to_string(),
        acceptance_criteria: "done".to_string(),
        recipe: serde_json::json!({}),
        attempt_id: "22222222-2222-2222-2222-222222222222".to_string(),
        attempt_token: "token".to_string(),
        worker_id: "worker-1".to_string(),
        incarnation: "33333333-3333-3333-3333-333333333333".to_string(),
        lease_expires_at: "2026-11-27T17:00:00Z".to_string(),
        deadline_at: "2026-11-27T18:00:00Z".to_string(),
        unit_name: "forge-coding-x".to_string(),
        task_kind: "feature".to_string(),
        defect: None,
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: None,
        feedback_id: None,
        feedback_sha256: None,
        repair_source_review_id: None,
        repair_candidate_commit: None,
        scope_plan_decision_id: None,
        parent_task_id: None,
        workflow_id: None,
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: None,
        workflow_feedback_sha256: None,
    }
}

#[test]
fn linked_input_requires_the_full_chain() {
    let mut lease = lease();
    assert!(!linked_candidate_input(&lease, None));
    lease.parent_task_id = Some("44444444-4444-4444-4444-444444444444".to_string());
    lease.repair_source_review_id = Some("55555555-5555-5555-5555-555555555555".to_string());
    lease.feedback_id = Some("66666666-6666-6666-6666-666666666666".to_string());
    lease.feedback_sha256 = Some("b".repeat(64));
    lease.repair_candidate_commit = Some("a".repeat(40));
    assert!(linked_candidate_input(&lease, None));
    assert!(linked_candidate_input(&lease, Some(&"a".repeat(40))));
    assert!(!linked_candidate_input(&lease, Some(&"c".repeat(40))));
    lease.base_revision = "d".repeat(40);
    assert!(!linked_candidate_input(&lease, None));
}

#[test]
fn manifest_read_enforces_the_guarded_discipline() {
    let dir = std::env::temp_dir().join(format!("forge-candidate-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("review.json");
    std::fs::write(&path, b"{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(read_manifest(&path, 65536).unwrap(), b"{}");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_manifest(&path, 65536).is_err());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(read_manifest(&path, 1).is_err());
    let link = dir.join("link.json");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(read_manifest(&link, 65536).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}
