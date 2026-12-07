//! Projects lease fields used to bind handoff evidence.

use forge_work::worker::lease::Lease;
use serde_json::{json, Value};

/// The lease as the JSON document the handoff validator binds
/// against (work_author_handoff_context reads lease fields by name).
pub(super) fn lease_as_value(lease: &Lease) -> Value {
    json!({
        "task_id": lease.task_id,
        "project_alias": lease.project_alias,
        "base_revision": lease.base_revision,
        "mode": lease.mode,
        "agent_profile": lease.agent_profile,
        "attempt_id": lease.attempt_id,
        "workflow_id": lease.workflow_id,
        "workflow_feedback_review_id": lease.workflow_feedback_review_id,
        "workflow_feedback_sha256": lease.workflow_feedback_sha256,
        "feedback_id": lease.feedback_id,
        "feedback_sha256": lease.feedback_sha256,
        "resume_attempt_id": lease.resume_attempt_id,
        "resume_workspace_digest": lease.resume_workspace_digest,
    })
}
