//! Portable coding-task contracts. Values carry no credentials or runtime paths.

mod catalog_schema;
mod cicd;
mod common;
mod delivery;
mod detail_schema;
mod request;
mod response;
mod retry;
mod review_schema;
mod workflow;

#[cfg(test)]
mod tests;

pub use catalog_schema::{
    valid_work_pr_url, McpConnection, McpConnectionState, McpPresence, McpPresenceReport,
    WorkAttemptPhase, WorkBackend, WorkCatalog, WorkEventKind, WorkListFilter, WorkListScope,
    WorkProfile, WorkProject, WorkPublication, WorkPublicationStatus, WorkScopeCounts, WorkStatus,
    WorkTransport, WorkWorkerStatus,
};
pub use cicd::*;
pub use common::{
    valid_work_hex, valid_work_label, valid_work_name, valid_work_request_id, valid_work_revision,
    valid_work_timestamp, work_timestamp_key, MAX_AGENT_RETRIES, MAX_WORK_CRITERIA_BYTES,
    MAX_WORK_INTEGER, MAX_WORK_PROMPT_BYTES, MAX_WORK_RESULT_BYTES, MAX_WORK_RESULT_PAGE_BYTES,
};
pub(super) use common::{optional_text, required_nullable, valid_gate_reference};
pub use delivery::*;
pub use detail_schema::{
    WorkAttempt, WorkDeadlineExtension, WorkDeadlineSignal, WorkEscalationCause, WorkEventActor,
    WorkEventAttribution, WorkEventFailure, WorkExternalProgress, WorkExternalResult,
    WorkFailureCause, WorkLogEvent, WorkProgress, WorkProgressStage, WorkResultManifest,
    WorkTaskDetail, WorkTaskSummary, WorkWorkflowProgress,
};
pub use request::{work_result_cursor, WorkRequest};
pub use response::{WorkFailure, WorkFailureReason, WorkReply, WorkResponse};
pub use retry::*;
pub use review_schema::{
    PipelineAvailability, PipelinePhase, PipelineStageState, PipelineStageStatus, WorkDefect,
    WorkDefectLink, WorkDefectLocation, WorkDefectSeverity, WorkFinding, WorkFindingCategory,
    WorkFindingStatus, WorkMode, WorkPlanDecision, WorkReviewDecision, WorkReviewSummary,
    WorkTaskKind,
};
pub use workflow::*;
