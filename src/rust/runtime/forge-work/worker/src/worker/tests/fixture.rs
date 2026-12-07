use super::super::*;

pub(super) fn lease() -> Lease {
    let attempt_id = "22222222-2222-2222-2222-222222222222";
    Lease {
        task_id: "11111111-1111-1111-1111-111111111111".to_string(),
        project_alias: "homelab".to_string(),
        base_revision: "a".repeat(40),
        mode: "implement".to_string(),
        agent_profile: "codex-author".to_string(),
        prompt: "do it".to_string(),
        acceptance_criteria: "done".to_string(),
        recipe: serde_json::json!({"backend": "codex", "model": "gpt-5"}),
        attempt_id: attempt_id.to_string(),
        attempt_token: "33333333-3333-3333-3333-333333333333".to_string(),
        worker_id: "worker-1".to_string(),
        incarnation: "44444444-4444-4444-4444-444444444444".to_string(),
        lease_expires_at: "2026-11-27T17:00:00Z".to_string(),
        deadline_at: "2026-11-27T18:00:00Z".to_string(),
        unit_name: crate::worker::supervisor::unit_name(attempt_id).unwrap(),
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
