use super::review_schema::valid_defect_metadata;
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkTaskSummary {
    #[serde(default)]
    pub task_kind: WorkTaskKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defect: Option<WorkDefect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filed_defects: Vec<WorkDefectLink>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_event: Option<WorkRetryEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<WorkDelivery>,
    pub task_id: String,
    pub correlation_id: String,
    pub project_alias: String,
    pub base_revision: String,
    pub mode: WorkMode,
    pub agent_profile: String,
    pub recipe_digest: String,
    pub status: WorkStatus,
    pub revision: u64,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Explicit false identifies manual history; missing metadata stays unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_phase: Option<WorkWorkflowPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_enabled: Option<bool>,
}
impl WorkTaskSummary {
    pub fn is_valid(&self) -> bool {
        valid_defect_metadata(self.task_kind, self.defect.as_ref())
            && self.filed_defects.len() <= 50
            && self.filed_defects.iter().all(|link| {
                valid_chat_id(&link.task_id)
                    && valid_work_label(&link.title, 512)
                    && link.title.chars().count() <= 128
            })
            && self
                .retry_event
                .as_ref()
                .is_none_or(WorkRetryEvent::is_valid)
            && self.delivery.as_ref().is_none_or(WorkDelivery::is_valid)
            && valid_chat_id(&self.task_id)
            && valid_chat_id(&self.correlation_id)
            && valid_work_name(&self.project_alias, 64)
            && valid_work_hex(&self.base_revision, 40)
            && valid_work_name(&self.agent_profile, 64)
            && valid_work_hex(&self.recipe_digest, 64)
            && valid_work_revision(self.revision)
            && valid_work_timestamp(&self.created_at)
            && self.updated_at.as_deref().is_none_or(valid_work_timestamp)
            && !(self.workflow_required == Some(false) && self.workflow_phase.is_some())
            && !(self.workflow_enabled.is_some() && self.workflow_phase.is_none())
            && self
                .title
                .as_deref()
                .is_none_or(|s| valid_work_label(s, 512) && s.chars().count() <= 128)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkAttempt {
    pub attempt_id: String,
    pub worker_id: String,
    pub phase: WorkAttemptPhase,
    pub started_at: String,
    #[serde(deserialize_with = "required_nullable")]
    pub finished_at: Option<String>,
    pub summary: String,
}
impl WorkAttempt {
    pub fn is_valid(&self) -> bool {
        valid_chat_id(&self.attempt_id)
            && valid_work_name(&self.worker_id, 128)
            && valid_work_timestamp(&self.started_at)
            && self.finished_at.as_deref().is_none_or(valid_work_timestamp)
            && optional_text(&self.summary, 4096)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkResultManifest {
    pub attempt_id: String,
    pub sha256: String,
    pub byte_count: u64,
    pub chunk_count: u32,
}
impl WorkResultManifest {
    pub fn is_valid(&self) -> bool {
        valid_chat_id(&self.attempt_id)
            && valid_work_hex(&self.sha256, 64)
            && (1..=MAX_WORK_RESULT_BYTES).contains(&self.byte_count)
            && (1..=1024).contains(&self.chunk_count)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkTaskDetail {
    #[serde(default)]
    pub task_kind: WorkTaskKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defect: Option<WorkDefect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filed_defects: Vec<WorkDefectLink>,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_event: Option<WorkRetryEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<WorkDelivery>,
    pub task_id: String,
    pub correlation_id: String,
    pub project_alias: String,
    pub base_revision: String,
    pub mode: WorkMode,
    pub agent_profile: String,
    pub recipe_digest: String,
    pub status: WorkStatus,
    pub revision: u64,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub prompt: String,
    pub acceptance_criteria: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<WorkAttempt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<WorkResultManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciliation_receipt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publication: Option<WorkPublication>,
    /// Only an explicit backend false admits the pre-feedback acceptance path.
    /// Missing metadata never establishes that a task is legacy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_required: Option<bool>,
    #[serde(default)]
    pub workflow_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<WorkWorkflowSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<WorkReviewSummary>,
    /// Authenticated external artifact; carries no native process or workspace proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_result: Option<WorkExternalResult>,
    /// Correlation-scoped Jenkins CI/CD runs, stages, and persistent agent branch state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_cicd: Option<WorkCorrelationCicd>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkExternalResult {
    pub assignment_id: String,
    pub provider: String,
    pub sha256: String,
    pub content: String,
    pub submitted_at: String,
    pub summary: String,
}
impl WorkExternalResult {
    pub fn is_valid(&self) -> bool {
        valid_chat_id(&self.assignment_id)
            && self.provider == "muse-db"
            && valid_work_hex(&self.sha256, 64)
            && valid_chat_text(&self.content, 256 * 1024)
            && valid_work_timestamp(&self.submitted_at)
            && valid_chat_text(&self.summary, 4096)
    }
}
impl WorkTaskDetail {
    pub fn summary(&self) -> WorkTaskSummary {
        WorkTaskSummary {
            task_kind: self.task_kind,
            defect: self.defect.clone(),
            filed_defects: self.filed_defects.clone(),
            retry_event: self.retry_event.clone(),
            delivery: self.delivery.clone(),
            task_id: self.task_id.clone(),
            correlation_id: self.correlation_id.clone(),
            project_alias: self.project_alias.clone(),
            base_revision: self.base_revision.clone(),
            mode: self.mode,
            agent_profile: self.agent_profile.clone(),
            recipe_digest: self.recipe_digest.clone(),
            status: self.status,
            revision: self.revision,
            created_at: self.created_at.clone(),
            updated_at: None,
            title: self.title.clone(),
            workflow_required: Some(self.workflow_required || self.workflow.is_some()),
            workflow_phase: self.workflow.as_ref().map(|w| w.phase),
            workflow_enabled: None,
        }
    }
    pub fn is_valid(&self) -> bool {
        self.summary().is_valid()
            && self.external_result.as_ref().is_none_or(|r| {
                r.is_valid()
                    && self.attempt.is_none()
                    && self.result.is_none()
                    && self.reconciliation_receipt_id.is_none()
                    && self.publication.is_none()
                    && self.review.is_none()
                    && self.review_required != Some(true)
                    && self
                        .workflow
                        .as_ref()
                        .is_none_or(|w| w.kind == WorkWorkflowKind::ExternalDatabase)
                    && (!self.workflow_required || self.workflow.is_some())
            })
            && self
                .workflow
                .as_ref()
                .is_none_or(WorkWorkflowSummary::is_valid)
            && self.review.as_ref().is_none_or(WorkReviewSummary::is_valid)
            && self
                .publication
                .as_ref()
                .is_none_or(WorkPublication::is_valid)
            && valid_chat_text(&self.prompt, MAX_WORK_PROMPT_BYTES)
            && valid_chat_text(&self.acceptance_criteria, MAX_WORK_CRITERIA_BYTES)
            && self.attempt.as_ref().is_none_or(WorkAttempt::is_valid)
            && self
                .result
                .as_ref()
                .is_none_or(WorkResultManifest::is_valid)
            && self
                .reconciliation_receipt_id
                .as_deref()
                .is_none_or(valid_chat_id)
            && self
                .attempt
                .as_ref()
                .zip(self.result.as_ref())
                .is_none_or(|(a, r)| a.attempt_id == r.attempt_id)
            && self
                .correlation_cicd
                .as_ref()
                .is_none_or(|c| c.is_valid() && c.correlation_id == self.correlation_id)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkLogEvent {
    pub event_id: String,
    pub correlation_id: String,
    pub sequence: u64,
    pub kind: WorkEventKind,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<WorkProgress>,
    /// The service verified this native attempt belongs to the selected task.
    #[serde(default)]
    pub progress_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_progress: Option<WorkExternalProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_progress: Option<WorkWorkflowProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<WorkEventAttribution>,
    /// Why a failed attempt failed (M46); absent on older events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<WorkEventFailure>,
    /// A recorded attempt deadline extension (M47); checkpoint events only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_extension: Option<WorkDeadlineExtension>,
}
/// Recorded stop-event provenance, not an inference from the current task status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkEventAttribution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<WorkEventActor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkEventActor {
    pub kind: String,
    pub id: String,
}
impl WorkEventAttribution {
    pub fn supports(kind: WorkEventKind) -> bool {
        matches!(
            kind,
            WorkEventKind::CancelRequested
                | WorkEventKind::Cancelled
                | WorkEventKind::NeedsReconcile
                | WorkEventKind::Failed
                | WorkEventKind::BlockedPermission
                | WorkEventKind::BlockedAuth
                | WorkEventKind::QuotaBlocked
        )
    }
    pub fn is_valid(&self, kind: WorkEventKind) -> bool {
        Self::supports(kind)
            && (self.actor.is_some() || self.cause.is_some())
            && self.actor.as_ref().is_none_or(|a| {
                matches!(
                    a.kind.as_str(),
                    "operator" | "coordinator" | "worker" | "agent" | "service" | "system"
                ) && !a.id.is_empty()
                    && a.id.len() <= 128
                    && a.id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.:@/-".contains(&c))
            })
            && self.cause.as_deref().is_none_or(|cause| match kind {
                WorkEventKind::CancelRequested | WorkEventKind::Cancelled => matches!(
                    cause,
                    "operator_request" | "workflow_cancelled" | "budget_exhausted" | "superseded"
                ),
                WorkEventKind::NeedsReconcile => matches!(
                    cause,
                    "lease_lost" | "deadline_exceeded" | "scope_stopped" | "interrupted"
                ),
                WorkEventKind::Failed => matches!(
                    cause,
                    "malformed_output"
                        | "policy_unavailable"
                        | "context_unavailable"
                        | "resource_bound"
                        | "agent_input"
                        | "agent_failed"
                ),
                _ => false,
            })
            && self.detail.as_ref().is_none_or(|d| {
                self.cause.is_some()
                    && !d.trim().is_empty()
                    && d.len() <= 512
                    && !d.chars().any(char::is_control)
            })
    }
    pub fn reason(&self) -> &str {
        match self.cause.as_deref() {
            Some("operator_request") => "Operator request",
            Some("workflow_cancelled") => "Workflow cancellation",
            Some("budget_exhausted") => "Retry or revision budget exhausted",
            Some("superseded") => "Superseded by other work",
            Some("lease_lost") => "Worker lease lost",
            Some("deadline_exceeded") => "Deadline exceeded",
            Some("scope_stopped") => "Process scope stopped",
            Some("interrupted") => "Worker interrupted",
            Some("malformed_output") => "Malformed agent output",
            Some("policy_unavailable") => "Execution policy unavailable",
            Some("context_unavailable") => "Repository or context unavailable",
            Some("resource_bound") => "Resource bound exceeded",
            Some("agent_input") => "Agent input not delivered",
            Some("agent_failed") => "Agent failed",
            _ => "Reason not recorded",
        }
    }
}
/// The worker's progress signal let a nearly due attempt deadline move.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkDeadlineExtension {
    pub attempt_id: String,
    pub extension_no: u8,
    pub previous_deadline: String,
    pub new_deadline: String,
    pub signal: WorkDeadlineSignal,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkDeadlineSignal {
    ProgressReport,
    Checkpoint,
    Output,
}
impl WorkDeadlineSignal {
    pub fn label(self) -> &'static str {
        match self {
            Self::ProgressReport => "progress report",
            Self::Checkpoint => "checkpoint",
            Self::Output => "agent output",
        }
    }
}
impl WorkDeadlineExtension {
    pub fn is_valid(&self) -> bool {
        fn utc_second(value: &str) -> bool {
            let b = value.as_bytes();
            b.len() == 20
                && b.iter().enumerate().all(|(i, c)| match i {
                    4 | 7 => *c == b'-',
                    10 => *c == b'T',
                    13 | 16 => *c == b':',
                    19 => *c == b'Z',
                    _ => c.is_ascii_digit(),
                })
        }
        valid_chat_id(&self.attempt_id)
            && (1..=64).contains(&self.extension_no)
            && utc_second(&self.previous_deadline)
            && utc_second(&self.new_deadline)
            && self.previous_deadline < self.new_deadline
    }
}
/// Machine-readable cause plus a bounded summary attached by the failing
/// component when the attempt failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkEventFailure {
    pub cause: WorkFailureCause,
    pub summary: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkFailureCause {
    MalformedOutput,
    PolicyUnavailable,
    ContextUnavailable,
    ResourceBound,
    AgentInput,
    AgentFailed,
}
impl WorkFailureCause {
    pub fn label(self) -> &'static str {
        match self {
            Self::MalformedOutput => "malformed agent output",
            Self::PolicyUnavailable => "execution policy unavailable",
            Self::ContextUnavailable => "repository or context unavailable",
            Self::ResourceBound => "resource bound exceeded",
            Self::AgentInput => "agent input not delivered",
            Self::AgentFailed => "agent failed",
        }
    }
}
impl WorkEventFailure {
    pub fn is_valid(&self) -> bool {
        self.summary.len() <= 512
            && self
                .summary
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkWorkflowProgress {
    pub workflow_id: String,
    pub phase: WorkWorkflowPhase,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_task_id: Option<String>,
    /// Machine-readable escalation cause; escalated checkpoints only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escalation_cause: Option<WorkEscalationCause>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkEscalationCause {
    ReviewVerdict,
    RetryExhausted,
    BudgetExhausted,
    GrantRevoked,
    AgentStopped,
    ReviewUnavailable,
    VerificationFailed,
    PublicationFailed,
    CandidateRepeated,
    Handoff,
    Unclassified,
}
impl WorkEscalationCause {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReviewVerdict => "reviewer escalated",
            Self::RetryExhausted => "retry attempts exhausted",
            Self::BudgetExhausted => "revision budget exhausted",
            Self::GrantRevoked => "grant revoked",
            Self::AgentStopped => "agent stopped",
            Self::ReviewUnavailable => "review unavailable",
            Self::VerificationFailed => "verification failed",
            Self::PublicationFailed => "publication failed",
            Self::CandidateRepeated => "identical candidate returned",
            Self::Handoff => "handed off",
            Self::Unclassified => "unclassified",
        }
    }
}
impl WorkWorkflowProgress {
    pub fn is_valid(&self) -> bool {
        valid_chat_id(&self.workflow_id)
            && self.related_task_id.as_deref().is_none_or(valid_chat_id)
            && (self.escalation_cause.is_none() || self.phase == WorkWorkflowPhase::Escalated)
            && valid_chat_text(&self.summary, 4096)
            && self
                .summary
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkExternalProgress {
    pub provider: String,
    pub assignment_id: String,
    pub generation: u32,
    pub summary: String,
}
impl WorkExternalProgress {
    pub fn is_valid(&self) -> bool {
        self.provider == "muse-db"
            && valid_chat_id(&self.assignment_id)
            && (1..=3).contains(&self.generation)
            && valid_chat_text(&self.summary, 4096)
            && self
                .summary
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkProgressStage {
    Plan,
    Progress,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkProgress {
    pub attempt_id: String,
    pub sequence: u16,
    pub stage: WorkProgressStage,
    pub summary: String,
}
impl WorkProgress {
    pub fn is_valid(&self) -> bool {
        valid_chat_id(&self.attempt_id)
            && (1..=128).contains(&self.sequence)
            && (self.stage == WorkProgressStage::Plan) == (self.sequence == 1)
            && !self.summary.trim().is_empty()
            && self.summary.len() <= 4096
            && self
                .summary
                .chars()
                .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
    }
}
