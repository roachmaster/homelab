//! work_workflow_continuation.py: private, explicitly
//! selected recovery of the default-role rollover incident.
//! No HTTP authority and no implementation approval. A locked
//! source fingerprint admits one new Plan in the original
//! workflow, retaining all spent allowances.
//!
//! The pure surface (task_binding / is_retained_source, the
//! command DTOs) came in F4a; the WorkflowContinuation service
//! lands here in F4f. The external recovery CLI that drives
//! it is S7 host composition.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::pinned_recipe::PinnedRecipe;
use crate::retry_events::is_id;
use crate::work_error::WorkError;
use crate::workflow::{denied, int_of, text, uuid_of, WorkflowStore};

pub const CONTINUATION_POLICY: &str = "forge-policy-incident-continuation-v1";
pub const CONTINUATION_PREFIX: &str = "policy-continuation:";
pub const INCIDENT: &str = "Workflow delegation or role grant is no longer current.";

/// task_binding: the four identity fields as strings-or-null
/// (Python str() over the row values).
pub fn task_binding(task: &Value) -> Value {
    let text = |key: &str| match task.get(key) {
        Some(Value::String(text)) => json!(text),
        Some(Value::Number(number)) => json!(number.to_string()),
        _ => Value::Null,
    };
    json!({
        "id": text("id"),
        "revision": text("revision"),
        "status": text("status"),
        "latest_attempt_id": text("latest_attempt_id"),
    })
}

pub fn is_retained_source(task: &Value, bindings: &[Value]) -> bool {
    let binding = task_binding(task);
    bindings.contains(&binding)
}

pub(super) fn note_valid(note: &str) -> bool {
    !note.trim().is_empty() && note.len() <= 1024 && !note.chars().any(|c| (c as u32) < 32)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyIncidentContinuation {
    pub project_alias: String,
    pub workflow_id: Uuid,
    pub source_sha256: String,
    pub idempotency_key: Uuid,
    pub note: String,
}

impl PolicyIncidentContinuation {
    pub fn new(
        project_alias: &str,
        workflow_id: Uuid,
        source_sha256: &str,
        idempotency_key: Uuid,
        note: &str,
    ) -> Result<Self, String> {
        let invalid = || "Invalid incident continuation".to_string();
        if !is_id(project_alias)
            || source_sha256.len() != 64
            || !source_sha256
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            || !note_valid(note)
        {
            return Err(invalid());
        }
        Ok(Self {
            project_alias: project_alias.to_string(),
            workflow_id,
            source_sha256: source_sha256.to_string(),
            idempotency_key,
            note: note.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnstartedPlanResume {
    pub project_alias: String,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub expected_revision: i64,
    pub reconciliation_receipt_id: Uuid,
    pub idempotency_key: Uuid,
    pub deployed_fix_revision: String,
}

impl UnstartedPlanResume {
    pub fn new(
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        expected_revision: i64,
        reconciliation_receipt_id: Uuid,
        idempotency_key: Uuid,
        deployed_fix_revision: &str,
    ) -> Result<Self, String> {
        let invalid = || "Invalid unstarted Plan resume".to_string();
        if !is_id(project_alias)
            || !(1..(1i64 << 53)).contains(&expected_revision)
            || deployed_fix_revision.len() != 40
            || !deployed_fix_revision
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err(invalid());
        }
        Ok(Self {
            project_alias: project_alias.to_string(),
            task_id,
            attempt_id,
            expected_revision,
            reconciliation_receipt_id,
            idempotency_key,
            deployed_fix_revision: deployed_fix_revision.to_string(),
        })
    }
}

/// ApprovedPlanDirectionResume: exact stopped first
/// implementation after a recovered and approved Plan. A
/// distinct type from UnstartedPlanResume because Python
/// dispatches on the exact class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovedPlanDirectionResume {
    pub inner: UnstartedPlanResume,
}

impl ApprovedPlanDirectionResume {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        expected_revision: i64,
        reconciliation_receipt_id: Uuid,
        idempotency_key: Uuid,
        deployed_fix_revision: &str,
    ) -> Result<Self, String> {
        Ok(Self {
            inner: UnstartedPlanResume::new(
                project_alias,
                task_id,
                attempt_id,
                expected_revision,
                reconciliation_receipt_id,
                idempotency_key,
                deployed_fix_revision,
            )?,
        })
    }
}

/// work_agent_branch.OWNED_FEATURE_BRANCHES, mirrored in
/// forge-work (the worker crate's copy is a sibling's; the
/// values are the profile -> owned feature branch contract).
pub const OWNED_FEATURE_BRANCHES: [(&str, &str); 7] = [
    ("grok-primary", "feature/grok"),
    ("agy-primary", "feature/agy"),
    ("codex-primary", "feature/codex"),
    ("codex-author", "feature/codex"),
    ("muse-primary", "feature/muse"),
    ("muse-db-primary", "feature/muse"),
    ("dot-primary", "feature/dot"),
];

/// The note the failed first Plan claim left behind; both
/// startup recoveries bind to it exactly.
pub const UNSTARTED_PLAN_NOTE: &str = "The prior Plan claim was rejected before native launch. The pristine pinned workspace was materialized and reconciled after that failure. Produce the fresh Plan; independent review remains required.";

/// BoundUnstartedPlanAuthority: one stopped, reconciled Plan
/// claim; no implementation approval (kind 'native_startup').
pub struct BoundUnstartedPlanAuthority {
    pub workflow_id: Uuid,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
}

impl BoundUnstartedPlanAuthority {
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if kind != "native_startup"
            || uuid_of(task, "id") != self.task_id
            || uuid_of(task, "workflow_id") != self.workflow_id
            || uuid_of(task, "latest_attempt_id") != self.attempt_id
            || int_of(task, "revision") != self.revision
            || text(task, "mode") != "plan"
            || text(task, "status") != "needs_reconcile"
        {
            return Err(denied());
        }
        Ok(())
    }
}

/// BoundPlanDirectionAuthority: once-only retry of a verified
/// Plan-to-code instruction delivery defect (kind
/// 'plan_direction').
pub struct BoundPlanDirectionAuthority {
    pub workflow_id: Uuid,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
    pub review_id: Option<Uuid>,
}

impl BoundPlanDirectionAuthority {
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if kind != "plan_direction"
            || uuid_of(task, "id") != self.task_id
            || uuid_of(task, "workflow_id") != self.workflow_id
            || uuid_of(task, "latest_attempt_id") != self.attempt_id
            || int_of(task, "revision") != self.revision
            || text(task, "mode") != "implement"
            || !matches!(text(task, "status"), "awaiting_review" | "needs_reconcile")
        {
            return Err(denied());
        }
        Ok(())
    }
}

/// The historical retry-evidence reader (Python's
/// NativeRetryEvidence): a private read-only port over the
/// retry-event tables, acquired only by the operator CLI -
/// the application role intentionally cannot enumerate them,
/// so composition supplies a separately-credentialed reader.
pub trait RetryEvidencePort {
    fn read(&self, owner: &str, project: &str, workflow_id: Uuid) -> Result<Vec<Value>, WorkError>;
}

pub(super) fn rejected(status: u16, code: &str) -> WorkError {
    WorkError::rejected(status, code)
}

pub(super) fn reconcile_required() -> WorkError {
    rejected(409, "reconcile_required")
}

pub(super) fn mismatch() -> WorkError {
    rejected(409, "result_mismatch")
}

pub(crate) fn recipe(
    flow: &WorkflowStore,
    snapshot: &Value,
    key: &str,
) -> Result<PinnedRecipe, WorkError> {
    PinnedRecipe::from_snapshot(snapshot, key, flow.native()).map_err(WorkError::store)
}

/// The stop-proof gate (systemd unit verifiably stopped), as
/// in the F4e services.
pub(super) fn stop_proof_ok(receipt: &Value, attempt: &Value) -> bool {
    let proof = &receipt["stop_proof"];
    proof["scope_stopped"].as_bool() == Some(true)
        && proof["source"].as_str() == Some("systemd")
        && proof["unit_name"] == attempt["unit_name"]
}

pub(super) fn evidence_exhausted(events: &[Value]) -> bool {
    events.iter().any(|event| {
        matches!(text(event, "status"), "open" | "exhausted")
            || int_of(event, "used") >= int_of(event, "attempt_limit")
    })
}

/// WorkflowContinuation: operator-owned port; composition
/// supplies the ready workflow store per call and the
/// historical retry-evidence reader at construction. The
/// profile -> configured-branch map comes from the worker
/// configuration (Python reads `flow.config.profiles[alias]`
/// .branch); it is injected because the coordinator config's
/// catalog profiles carry no branch.
pub struct WorkflowContinuation {
    evidence: Box<dyn RetryEvidencePort>,
    profile_branches: Vec<(String, String)>,
}

mod execute;
mod resume;

#[cfg(test)]
mod tests;
