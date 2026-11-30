use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkFailure {
    InvalidRequest,
    Denied,
    NotFound,
    IdempotencyConflict,
    RevisionConflict,
    NotCancellable,
    QueueFull,
    Unavailable,
    ReconcileRequired,
    NotReviewable,
    StaleReconciliation,
    ResultMismatch,
}
impl WorkFailure {
    pub fn status(self) -> u16 {
        match self {
            Self::InvalidRequest => 400,
            Self::Denied => 403,
            Self::NotFound => 404,
            Self::QueueFull | Self::Unavailable => 503,
            _ => 409,
        }
    }
}
/// Optional refinement of a `result_mismatch` or `denied` submit failure.
///
/// It names only which part of the caller's own submission was stale or not
/// granted, so the operator can tell what to refresh without a digest diff.
/// Clients that read only `code` keep working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkFailureReason {
    #[serde(rename = "defect.task_kind")]
    DefectTaskKind,
    #[serde(rename = "defect.task_kind_filter")]
    DefectTaskKindFilter,
    #[serde(rename = "defect.unexpected_payload")]
    DefectUnexpectedPayload,
    #[serde(rename = "defect.fields")]
    DefectFields,
    #[serde(rename = "defect.summary")]
    DefectSummary,
    #[serde(rename = "defect.location")]
    DefectLocation,
    #[serde(rename = "defect.location.repo_path")]
    DefectLocationRepoPath,
    #[serde(rename = "defect.location.function")]
    DefectLocationFunction,
    #[serde(rename = "defect.location.commit")]
    DefectLocationCommit,
    #[serde(rename = "defect.observed_behavior")]
    DefectObservedBehavior,
    #[serde(rename = "defect.expected_behavior")]
    DefectExpectedBehavior,
    #[serde(rename = "defect.severity")]
    DefectSeverity,
    #[serde(rename = "defect.evidence")]
    DefectEvidence,
    #[serde(rename = "defect.discovering_task_id")]
    DefectDiscoveringTaskId,
    #[serde(rename = "defect.discovering_workflow_id")]
    DefectDiscoveringWorkflowId,

    BaseStale,
    PolicyStale,
    PolicyMissing,
    PolicyNotApplicable,
    WorkflowMode,
    WorkflowProfile,
    ModeNotGranted,
    ProfileNotGranted,
    ProfileDisabled,
    ProfileModeNotAllowed,
}
impl WorkFailureReason {
    /// The failure code this reason may refine.
    pub fn code(self) -> WorkFailure {
        match self {
            Self::DefectTaskKind
            | Self::DefectTaskKindFilter
            | Self::DefectUnexpectedPayload
            | Self::DefectFields
            | Self::DefectSummary
            | Self::DefectLocation
            | Self::DefectLocationRepoPath
            | Self::DefectLocationFunction
            | Self::DefectLocationCommit
            | Self::DefectObservedBehavior
            | Self::DefectExpectedBehavior
            | Self::DefectSeverity
            | Self::DefectEvidence
            | Self::DefectDiscoveringTaskId
            | Self::DefectDiscoveringWorkflowId => WorkFailure::InvalidRequest,
            Self::BaseStale
            | Self::PolicyStale
            | Self::PolicyMissing
            | Self::PolicyNotApplicable
            | Self::WorkflowMode
            | Self::WorkflowProfile => WorkFailure::ResultMismatch,
            Self::ModeNotGranted
            | Self::ProfileNotGranted
            | Self::ProfileDisabled
            | Self::ProfileModeNotAllowed => WorkFailure::Denied,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkResponse {
    WorkCatalog {
        request_id: String,
        projects: Vec<WorkProject>,
        profiles: Vec<WorkProfile>,
        worker_status: WorkWorkerStatus,
        #[serde(deserialize_with = "required_nullable")]
        observed_at: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        agent_branches: Vec<AgentBranchState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mcp_presence: Option<McpPresence>,
    },
    WorkSubmitted {
        request_id: String,
        task_id: String,
        project_alias: String,
        revision: u64,
        status: WorkStatus,
        recipe_digest: String,
    },
    WorkOpened {
        request_id: String,
        task: Box<WorkTaskDetail>,
    },
    WorkListed {
        request_id: String,
        project_alias: String,
        tasks: Vec<WorkTaskSummary>,
        #[serde(deserialize_with = "required_nullable")]
        next_cursor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope_counts: Option<WorkScopeCounts>,
    },
    WorkEvents {
        request_id: String,
        project_alias: String,
        task_id: String,
        revision: u64,
        status: WorkStatus,
        events: Vec<WorkLogEvent>,
        next_sequence: u64,
    },
    WorkCancelRecorded {
        request_id: String,
        project_alias: String,
        task_id: String,
        base_revision: u64,
        revision: u64,
        status: WorkStatus,
    },
    WorkResultPage {
        request_id: String,
        project_alias: String,
        task_id: String,
        attempt_id: String,
        result_digest: String,
        content: String,
        offset_bytes: u64,
        #[serde(deserialize_with = "required_nullable")]
        next_cursor: Option<String>,
        complete: bool,
        total_bytes: u64,
    },
    WorkAccepted {
        request_id: String,
        project_alias: String,
        task_id: String,
        base_revision: u64,
        revision: u64,
        status: WorkStatus,
    },
    WorkPlanDecided {
        request_id: String,
        project_alias: String,
        task_id: String,
        base_revision: u64,
        revision: u64,
        status: WorkStatus,
        mode: WorkMode,
    },
    WorkResumed {
        request_id: String,
        project_alias: String,
        task_id: String,
        base_revision: u64,
        revision: u64,
        status: WorkStatus,
        recipe_digest: String,
    },
    WorkReviewDecided {
        request_id: String,
        project_alias: String,
        task_id: String,
        base_revision: u64,
        revision: u64,
        status: WorkStatus,
        review_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repair_task_id: Option<String>,
    },
    WorkRepairSubmitted {
        request_id: String,
        project_alias: String,
        task_id: String,
        base_revision: u64,
        revision: u64,
        status: WorkStatus,
        #[serde(default)]
        repair_task_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review_id: Option<String>,
    },
    WorkPublicationRetryQueued {
        request_id: String,
        project_alias: String,
        task_id: String,
        base_revision: u64,
        revision: u64,
        status: WorkStatus,
        publication_id: String,
    },
    WorkCicdStageLogPage {
        request_id: String,
        project_alias: String,
        task_id: String,
        correlation_id: String,
        action_id: String,
        stage_id: String,
        view: WorkCicdStageView,
        content: String,
        truncated: bool,
        total_bytes: u64,
        byte_offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_cursor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prev_cursor: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tests_passed: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tests_failed: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tests_skipped: Option<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        test_cases: Vec<WorkCicdTestCase>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_excerpt: Option<String>,
    },
    WorkFailed {
        request_id: String,
        code: WorkFailure,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<WorkFailureReason>,
    },
}
pub type WorkReply = WorkResponse;
impl WorkResponse {
    pub fn request_id(&self) -> &str {
        match self {
            Self::WorkCatalog { request_id, .. }
            | Self::WorkSubmitted { request_id, .. }
            | Self::WorkOpened { request_id, .. }
            | Self::WorkListed { request_id, .. }
            | Self::WorkEvents { request_id, .. }
            | Self::WorkCancelRecorded { request_id, .. }
            | Self::WorkResultPage { request_id, .. }
            | Self::WorkAccepted { request_id, .. }
            | Self::WorkResumed { request_id, .. }
            | Self::WorkPlanDecided { request_id, .. }
            | Self::WorkReviewDecided { request_id, .. }
            | Self::WorkRepairSubmitted { request_id, .. }
            | Self::WorkPublicationRetryQueued { request_id, .. }
            | Self::WorkCicdStageLogPage { request_id, .. }
            | Self::WorkFailed { request_id, .. } => request_id,
        }
    }
    pub fn valid_for(&self, request: &WorkRequest, http_status: u16) -> bool {
        if self.request_id() != request.request_id() || !request.is_valid() {
            return false;
        }
        let project = |p: &str| request.project_alias() == Some(p);
        let task = |id: &str| request.task_id() == Some(id);
        let step = |base: u64, revision: u64| {
            valid_work_revision(base)
                && valid_work_revision(revision)
                && base.checked_add(1) == Some(revision)
        };
        match (self, request) {
            (Self::WorkFailed { code, reason, .. }, _) => {
                http_status == code.status()
                    && reason.is_none_or(|reason| {
                        reason.code() == *code
                            && (matches!(request, WorkRequest::WorkSubmit { .. })
                                || (reason == WorkFailureReason::DefectTaskKindFilter
                                    && matches!(request, WorkRequest::WorkList { .. })))
                    })
            }
            (
                Self::WorkCatalog {
                    projects,
                    profiles,
                    worker_status,
                    observed_at,
                    agent_branches,
                    mcp_presence,
                    ..
                },
                WorkRequest::WorkCatalog { .. },
            ) => {
                http_status == 200
                    && WorkCatalog {
                        projects: projects.clone(),
                        profiles: profiles.clone(),
                        worker_status: *worker_status,
                        observed_at: observed_at.clone(),
                        agent_branches: agent_branches.clone(),
                        mcp_presence: mcp_presence.clone(),
                    }
                    .is_valid()
            }
            (
                Self::WorkSubmitted {
                    task_id,
                    project_alias,
                    revision,
                    status,
                    recipe_digest,
                    ..
                },
                WorkRequest::WorkSubmit { .. },
            ) => {
                http_status == 202
                    && project(project_alias)
                    && valid_chat_id(task_id)
                    && *revision == 1
                    && *status == WorkStatus::Queued
                    && valid_work_hex(recipe_digest, 64)
            }
            (Self::WorkOpened { task: detail, .. }, WorkRequest::WorkGet { .. }) => {
                http_status == 200
                    && task(&detail.task_id)
                    && project(&detail.project_alias)
                    && detail.is_valid()
            }
            (
                Self::WorkListed {
                    project_alias,
                    tasks,
                    next_cursor,
                    scope_counts,
                    ..
                },
                WorkRequest::WorkList {
                    task_kind_filter,
                    status_filter,
                    limit,
                    cursor,
                    ..
                },
            ) => {
                http_status == 200
                    && project(project_alias)
                    && tasks.len() <= *limit
                    && tasks.iter().all(|t| {
                        t.is_valid()
                            && project(&t.project_alias)
                            && task_kind_filter.is_none_or(|kind| kind == t.task_kind)
                            && status_filter.is_none_or(|s| s.accepts(t))
                            && (!matches!(status_filter, Some(WorkListFilter::Scope(_)))
                                || t.updated_at.is_some())
                            && (!matches!(status_filter, Some(WorkListFilter::Scope(_)))
                                || t.workflow_phase.is_none()
                                || t.workflow_enabled.is_some())
                            && cursor.as_deref() != Some(&t.task_id)
                    })
                    && tasks
                        .iter()
                        .map(|t| &t.task_id)
                        .collect::<BTreeSet<_>>()
                        .len()
                        == tasks.len()
                    && tasks.windows(2).all(|p| {
                        if matches!(status_filter, Some(WorkListFilter::Scope(_))) {
                            work_timestamp_key(p[0].updated_at.as_deref().unwrap_or(""))
                                .zip(work_timestamp_key(p[1].updated_at.as_deref().unwrap_or("")))
                                .is_some_and(|(a, b)| (a, &p[0].task_id) > (b, &p[1].task_id))
                        } else {
                            work_timestamp_key(&p[0].created_at)
                                .zip(work_timestamp_key(&p[1].created_at))
                                .is_some_and(|(a, b)| (a, &p[0].task_id) < (b, &p[1].task_id))
                        }
                    })
                    && scope_counts.as_ref().is_none_or(WorkScopeCounts::is_valid)
                    && (!matches!(status_filter, Some(WorkListFilter::Scope(_)))
                        || scope_counts.is_some())
                    && match (status_filter, scope_counts) {
                        (Some(WorkListFilter::Scope(scope)), Some(counts)) => {
                            counts.count(*scope) >= tasks.len() as u64
                        }
                        _ => true,
                    }
                    && next_cursor.as_ref().is_none_or(|c| {
                        valid_chat_id(c) && tasks.last().is_some_and(|t| &t.task_id == c)
                    })
            }
            (
                Self::WorkEvents {
                    project_alias,
                    task_id,
                    revision,
                    events,
                    next_sequence,
                    ..
                },
                WorkRequest::WorkEvents {
                    after_sequence,
                    limit,
                    ..
                },
            ) => {
                http_status == 200
                    && project(project_alias)
                    && task(task_id)
                    && valid_work_revision(*revision)
                    && events.len() <= *limit
                    && events.iter().all(|e| {
                        valid_chat_id(&e.event_id)
                            && valid_chat_id(&e.correlation_id)
                            && valid_work_revision(e.sequence)
                            && e.sequence > *after_sequence
                            && valid_work_timestamp(&e.created_at)
                            && e.progress
                                .as_ref()
                                .is_none_or(|p| e.kind == WorkEventKind::Checkpoint && p.is_valid())
                            && e.external_progress
                                .as_ref()
                                .is_none_or(|p| e.kind == WorkEventKind::Checkpoint && p.is_valid())
                            && e.workflow_progress
                                .as_ref()
                                .is_none_or(|p| e.kind == WorkEventKind::Checkpoint && p.is_valid())
                            && [
                                e.progress.is_some(),
                                e.external_progress.is_some(),
                                e.workflow_progress.is_some(),
                            ]
                            .into_iter()
                            .filter(|v| *v)
                            .count()
                                <= 1
                            && (!e.progress_verified || e.progress.is_some())
                            && e.attribution.as_ref().is_none_or(|a| a.is_valid(e.kind))
                            && e.failure
                                .as_ref()
                                .is_none_or(|f| e.kind == WorkEventKind::Failed && f.is_valid())
                            && e.deadline_extension.as_ref().is_none_or(|x| {
                                e.kind == WorkEventKind::Checkpoint
                                    && x.is_valid()
                                    && e.progress.is_none()
                                    && e.external_progress.is_none()
                                    && e.workflow_progress.is_none()
                            })
                    })
                    && events
                        .iter()
                        .map(|e| &e.event_id)
                        .collect::<BTreeSet<_>>()
                        .len()
                        == events.len()
                    && events.windows(2).all(|p| p[0].sequence < p[1].sequence)
                    && *next_sequence == events.last().map_or(*after_sequence, |e| e.sequence)
            }
            (
                Self::WorkCancelRecorded {
                    project_alias,
                    task_id,
                    base_revision,
                    revision,
                    status,
                    ..
                },
                WorkRequest::WorkCancel {
                    expected_revision, ..
                },
            ) => {
                http_status == 200
                    && project(project_alias)
                    && task(task_id)
                    && base_revision == expected_revision
                    && step(*base_revision, *revision)
                    && matches!(status, WorkStatus::Cancelled | WorkStatus::CancelRequested)
            }
            (
                Self::WorkAccepted {
                    project_alias,
                    task_id,
                    base_revision,
                    revision,
                    status,
                    ..
                },
                WorkRequest::WorkAccept {
                    expected_revision, ..
                },
            ) => {
                http_status == 200
                    && project(project_alias)
                    && task(task_id)
                    && base_revision == expected_revision
                    && step(*base_revision, *revision)
                    && *status == WorkStatus::Completed
            }
            (
                Self::WorkPlanDecided {
                    project_alias,
                    task_id,
                    base_revision,
                    revision,
                    status,
                    mode,
                    ..
                },
                WorkRequest::WorkPlanDecide {
                    expected_revision,
                    decision,
                    ..
                },
            ) => {
                project(project_alias)
                    && task(task_id)
                    && base_revision == expected_revision
                    && step(*base_revision, *revision)
                    && *mode == decision.mode()
                    && if *decision == WorkPlanDecision::Cancel {
                        http_status == 200 && *status == WorkStatus::Cancelled
                    } else {
                        http_status == 202 && *status == WorkStatus::Queued
                    }
            }
            (
                Self::WorkResumed {
                    project_alias,
                    task_id,
                    base_revision,
                    revision,
                    status,
                    recipe_digest,
                    ..
                },
                WorkRequest::WorkResume {
                    expected_revision, ..
                },
            ) => {
                http_status == 202
                    && project(project_alias)
                    && task(task_id)
                    && base_revision == expected_revision
                    && step(*base_revision, *revision)
                    && *status == WorkStatus::Queued
                    && valid_work_hex(recipe_digest, 64)
            }
            (
                Self::WorkReviewDecided {
                    project_alias,
                    task_id,
                    base_revision,
                    revision,
                    status,
                    review_id,
                    repair_task_id,
                    ..
                },
                WorkRequest::WorkReviewDecide {
                    expected_revision,
                    review_id: expected_review,
                    decision,
                    ..
                },
            ) => {
                matches!(http_status, 200 | 202)
                    && project(project_alias)
                    && task(task_id)
                    && base_revision == expected_revision
                    && step(*base_revision, *revision)
                    && repair_task_id
                        .as_deref()
                        .is_none_or(|id| valid_chat_id(id) && id != task_id)
                    && (repair_task_id.is_none() || *decision == WorkReviewDecision::Repair)
                    && match decision {
                        // A verification retry appends a review, while other
                        // decisions retain the admitted target identity.
                        WorkReviewDecision::RetryInfrastructure => {
                            valid_chat_id(review_id)
                                && review_id != expected_review
                                && *status == WorkStatus::AwaitingReview
                        }
                        WorkReviewDecision::Cancel => {
                            review_id == expected_review && *status == WorkStatus::Cancelled
                        }
                        _ => review_id == expected_review && *status != WorkStatus::Completed,
                    }
            }
            (
                Self::WorkRepairSubmitted {
                    project_alias,
                    task_id,
                    base_revision,
                    revision,
                    repair_task_id,
                    review_id,
                    ..
                },
                WorkRequest::WorkRepair {
                    expected_revision, ..
                },
            ) => {
                http_status == 202
                    && project(project_alias)
                    && task(task_id)
                    && base_revision == expected_revision
                    && step(*base_revision, *revision)
                    && repair_task_id
                        .as_deref()
                        .is_none_or(|id| valid_chat_id(id) && id != task_id)
                    && review_id.as_deref().is_none_or(valid_chat_id)
                    && (repair_task_id.is_some() || review_id.is_some())
            }
            (
                Self::WorkPublicationRetryQueued {
                    project_alias,
                    task_id,
                    base_revision,
                    revision,
                    publication_id,
                    ..
                },
                WorkRequest::WorkPublicationRetry {
                    expected_revision, ..
                },
            ) => {
                http_status == 202
                    && project(project_alias)
                    && task(task_id)
                    && base_revision == expected_revision
                    && step(*base_revision, *revision)
                    && valid_chat_id(publication_id)
            }
            (
                Self::WorkResultPage {
                    project_alias,
                    task_id,
                    attempt_id,
                    result_digest,
                    content,
                    offset_bytes,
                    next_cursor,
                    complete,
                    total_bytes,
                    ..
                },
                WorkRequest::WorkResult {
                    attempt_id: requested,
                    cursor,
                    limit_bytes,
                    ..
                },
            ) => {
                let wanted = cursor.as_deref().and_then(work_result_cursor);
                let end = offset_bytes.checked_add(content.len() as u64);
                http_status == 200
                    && project(project_alias)
                    && task(task_id)
                    && attempt_id == requested
                    && valid_work_hex(result_digest, 64)
                    && content.len() <= *limit_bytes
                    && *total_bytes > 0
                    && *total_bytes <= MAX_WORK_RESULT_BYTES
                    && *offset_bytes == wanted.map_or(0, |(_, n)| n)
                    && wanted.is_none_or(|(d, _)| d == result_digest)
                    && end.is_some_and(|n| n <= *total_bytes)
                    && if *complete {
                        next_cursor.is_none() && end == Some(*total_bytes)
                    } else {
                        !content.is_empty()
                            && next_cursor
                                .as_deref()
                                .and_then(work_result_cursor)
                                .is_some_and(|(d, n)| {
                                    d == result_digest && Some(n) == end && n < *total_bytes
                                })
                    }
            }
            (
                Self::WorkCicdStageLogPage {
                    project_alias,
                    task_id,
                    correlation_id,
                    action_id,
                    stage_id,
                    view,
                    content,
                    truncated,
                    total_bytes,
                    byte_offset,
                    next_cursor,
                    prev_cursor,
                    tests_passed,
                    tests_failed,
                    tests_skipped,
                    test_cases,
                    error_excerpt,
                    ..
                },
                WorkRequest::WorkCicdStageLog {
                    correlation_id: req_correlation,
                    action_id: req_action,
                    stage_id: req_stage,
                    view: req_view,
                    cursor,
                    limit_bytes,
                    ..
                },
            ) => {
                let wanted = cursor.as_deref().and_then(work_result_cursor);
                let end = byte_offset.checked_add(content.len() as u64);
                http_status == 200
                    && project(project_alias)
                    && task(task_id)
                    && correlation_id == req_correlation
                    && action_id == req_action
                    && stage_id == req_stage
                    && view == req_view
                    && content.len() <= *limit_bytes
                    && content.len() <= MAX_CICD_STAGE_LOG_PAGE_BYTES
                    && *total_bytes <= MAX_CICD_STAGE_LOG_BYTES
                    && *byte_offset == wanted.map_or(0, |(_, n)| n)
                    && end.is_some_and(|n| n <= *total_bytes)
                    && (*truncated == end.is_some_and(|n| n < *total_bytes))
                    && next_cursor
                        .as_deref()
                        .is_none_or(|c| work_result_cursor(c).is_some())
                    && prev_cursor
                        .as_deref()
                        .is_none_or(|c| work_result_cursor(c).is_some())
                    && (*truncated == next_cursor.is_some())
                    && tests_passed.is_none_or(|n| n <= MAX_WORK_INTEGER)
                    && tests_failed.is_none_or(|n| n <= MAX_WORK_INTEGER)
                    && tests_skipped.is_none_or(|n| n <= MAX_WORK_INTEGER)
                    && test_cases.len() <= MAX_CICD_TEST_CASES
                    && test_cases.iter().all(WorkCicdTestCase::is_valid)
                    && error_excerpt
                        .as_deref()
                        .is_none_or(|e| optional_text(e, MAX_CICD_ERROR_EXCERPT_BYTES))
            }
            _ => false,
        }
    }
}
