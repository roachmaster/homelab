//! Exact frozen control intent encodings, shared by writers and receipt-only
//! lookups. Recipe/catalog state is deliberately not part of these identities.
use crate::{
    canonical::{canonical_json, sha256_hex},
    decision_requests::{PlanDecideRequest, RepairRequest, ReviewDecideRequest},
    work_requests::ResumeRequest,
};
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlReplayAction {
    Resume,
    PlanDecide,
    ReviewDecide,
    Repair,
}
impl ControlReplayAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Resume => "resume",
            Self::PlanDecide => "plan_decide",
            Self::ReviewDecide => "review_decide",
            Self::Repair => "repair",
        }
    }
}
/// Internal exact receipt lookup; never constructed from a public JSON command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlReplayRequest {
    pub action: ControlReplayAction,
    pub project_alias: String,
    pub task_id: Uuid,
    pub idempotency_key: String,
    pub expected_revision: i64,
    pub intent_digest: String,
    /// Resume retains its pre-existing current mode-grant fence before replay.
    pub allowed_modes: Option<Vec<String>>,
}
fn build(
    action: ControlReplayAction,
    project: &str,
    task: Uuid,
    key: &str,
    expected_revision: i64,
    intent: Value,
) -> ControlReplayRequest {
    ControlReplayRequest {
        action,
        project_alias: project.into(),
        task_id: task,
        idempotency_key: key.into(),
        expected_revision,
        intent_digest: sha256_hex(canonical_json(&intent).as_bytes()),
        allowed_modes: None,
    }
}
pub(crate) fn resume_intent(
    project_alias: &str,
    task_id: &str,
    expected_revision: i64,
    agent_profile: &str,
    reconciliation_receipt_id: &str,
    note: &str,
) -> Value {
    json!({
        "project_alias": project_alias,
        "task_id": task_id,
        "expected_revision": expected_revision,
        "agent_profile": agent_profile,
        "reconciliation_receipt_id": reconciliation_receipt_id,
        "note": note,
    })
}

pub fn resume(request: &ResumeRequest) -> ControlReplayRequest {
    let mut result = build(
        ControlReplayAction::Resume,
        &request.project_alias,
        request.task_id,
        &request.idempotency_key,
        request.expected_revision,
        resume_intent(
            &request.project_alias,
            &request.task_id.to_string(),
            request.expected_revision,
            &request.agent_profile,
            &request.reconciliation_receipt_id.to_string(),
            &request.note,
        ),
    );
    result.allowed_modes = Some(request.allowed_modes.clone());
    result
}
pub fn plan(request: &PlanDecideRequest) -> ControlReplayRequest {
    let mut intent = json!({"action":"plan_decide","project_alias":request.project_alias,"task_id":request.task_id.to_string(),"expected_revision":request.expected_revision,"plan_attempt_id":request.plan_attempt_id.to_string(),"plan_sha256":request.plan_sha256,"decision":request.decision.as_str(),"agent_profile":request.agent_profile,"note":request.note});
    if request.auto_repair {
        intent["auto_repair"] = json!(true);
    }
    build(
        ControlReplayAction::PlanDecide,
        &request.project_alias,
        request.task_id,
        &request.idempotency_key,
        request.expected_revision,
        intent,
    )
}
pub fn review(request: &ReviewDecideRequest) -> ControlReplayRequest {
    build(
        ControlReplayAction::ReviewDecide,
        &request.project_alias,
        request.task_id,
        &request.idempotency_key,
        request.expected_revision,
        json!({"action":"review_decide","project_alias":request.project_alias,"task_id":request.task_id.to_string(),"expected_revision":request.expected_revision,"review_id":request.review_id.to_string(),"decision":request.decision.as_str(),"agent_profile":request.agent_profile,"note":request.note,"findings":request.findings,"verified_finding_ids":request.verified_finding_ids}),
    )
}
pub fn repair(request: &RepairRequest) -> ControlReplayRequest {
    build(
        ControlReplayAction::Repair,
        &request.project_alias,
        request.task_id,
        &request.idempotency_key,
        request.expected_revision,
        json!({"action":"repair","project_alias":request.project_alias,"task_id":request.task_id.to_string(),"expected_revision":request.expected_revision,"candidate_commit":request.candidate_commit,"agent_profile":request.agent_profile,"note":request.note,"findings":request.findings}),
    )
}
