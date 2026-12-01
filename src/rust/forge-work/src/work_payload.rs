use crate::decision_requests::{
    ExternalOverrideRequest, ExternalRecoveryRequest, PlanDecideRequest, PublicationRetryRequest,
    RepairRequest, ReviewDecideRequest,
};
use crate::work_error::WorkError;
use crate::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use forge_core::ingress::{Payload, RouteKey};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// One kind per bridge destination (15) - the Payload kind the
/// bridge checks against the registered route before any handler runs.
pub enum WorkKind {
    Submit,
    Get,
    List,
    Events,
    Cancel,
    Result,
    Accept,
    Resume,
    PlanDecide,
    ReviewDecide,
    Repair,
    PublicationRetry,
    CicdStageLog,
    ApproveExternalPlanOverride,
    RecoverExternalReviewInfrastructure,
}

/// A derived grouping of destinations (read / control / decision)
/// for metrics and policy checks; routing never uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkCategory {
    Read,
    Control,
    Decision,
}

impl WorkKind {
    /// The kind's fixed destination string (the RouteKey destination).
    pub fn destination(&self) -> &'static str {
        match self {
            WorkKind::Submit => "work.submit",
            WorkKind::Get => "work.get",
            WorkKind::List => "work.list",
            WorkKind::Events => "work.events",
            WorkKind::Cancel => "work.cancel",
            WorkKind::Result => "work.result",
            WorkKind::Accept => "work.accept",
            WorkKind::Resume => "work.resume",
            WorkKind::PlanDecide => "work.plan_decide",
            WorkKind::ReviewDecide => "work.review_decide",
            WorkKind::Repair => "work.repair",
            WorkKind::PublicationRetry => "work.publication_retry",
            WorkKind::CicdStageLog => "work.cicd_stage_log",
            WorkKind::ApproveExternalPlanOverride => "work.approve_external_plan_override",
            WorkKind::RecoverExternalReviewInfrastructure => {
                "work.recover_external_review_infrastructure"
            }
        }
    }

    /// The kind's derived category.
    pub fn category(&self) -> WorkCategory {
        match self {
            WorkKind::Get
            | WorkKind::List
            | WorkKind::Events
            | WorkKind::Result
            | WorkKind::CicdStageLog => WorkCategory::Read,
            WorkKind::Submit | WorkKind::Cancel | WorkKind::Accept | WorkKind::Resume => {
                WorkCategory::Control
            }
            WorkKind::PlanDecide
            | WorkKind::ReviewDecide
            | WorkKind::Repair
            | WorkKind::PublicationRetry
            | WorkKind::ApproveExternalPlanOverride
            | WorkKind::RecoverExternalReviewInfrastructure => WorkCategory::Decision,
        }
    }
}

/// The request sum the bridge carries: control variants wrap the
/// request structs; read variants carry their fields inline.
#[derive(Debug, Clone, PartialEq)]
pub enum WorkPayload {
    Submit(SubmitRequest),
    /// Internal receipt lookup; shares the Submit admission policy and route.
    /// No public JSON command selects this payload.
    SubmitReplay(SubmitRequest),
    /// Internal exact receipt query on the corresponding normal control route.
    ControlReplay(crate::control_replay::ControlReplayRequest),
    Get {
        project_alias: String,
        task_id: Uuid,
    },
    List {
        project_alias: String,
        status_filter: Option<String>,
        limit: i64,
        cursor_task_id: Option<Uuid>,
        delivery_visible: bool,
        task_kind_filter: Option<String>,
    },
    Events {
        project_alias: String,
        task_id: Uuid,
        after_sequence: i64,
        limit: i64,
    },
    Cancel(CancelRequest),
    Result {
        project_alias: String,
        task_id: Uuid,
        attempt_id: Uuid,
        cursor: Option<String>,
        limit_bytes: i64,
    },
    Accept(AcceptRequest),
    Resume(ResumeRequest),
    PlanDecide(PlanDecideRequest),
    ReviewDecide(ReviewDecideRequest),
    Repair(RepairRequest),
    PublicationRetry(PublicationRetryRequest),
    CicdStageLog {
        project_alias: String,
        task_id: Uuid,
        correlation_id: Uuid,
        action_id: Uuid,
        stage_id: String,
        view: String,
        cursor_token: Option<String>,
        delivery_enabled: bool,
        limit_bytes: i64,
    },
    ApproveExternalPlanOverride(ExternalOverrideRequest),
    RecoverExternalReviewInfrastructure(ExternalRecoveryRequest),
}

impl Payload for WorkPayload {
    type Kind = WorkKind;

    fn kind(&self) -> WorkKind {
        match self {
            WorkPayload::Submit(_) | WorkPayload::SubmitReplay(_) => WorkKind::Submit,
            WorkPayload::ControlReplay(request) => match request.action {
                crate::control_replay::ControlReplayAction::Resume => WorkKind::Resume,
                crate::control_replay::ControlReplayAction::PlanDecide => WorkKind::PlanDecide,
                crate::control_replay::ControlReplayAction::ReviewDecide => WorkKind::ReviewDecide,
                crate::control_replay::ControlReplayAction::Repair => WorkKind::Repair,
            },
            WorkPayload::Get { .. } => WorkKind::Get,
            WorkPayload::List { .. } => WorkKind::List,
            WorkPayload::Events { .. } => WorkKind::Events,
            WorkPayload::Cancel(_) => WorkKind::Cancel,
            WorkPayload::Result { .. } => WorkKind::Result,
            WorkPayload::Accept(_) => WorkKind::Accept,
            WorkPayload::Resume(_) => WorkKind::Resume,
            WorkPayload::PlanDecide(_) => WorkKind::PlanDecide,
            WorkPayload::ReviewDecide(_) => WorkKind::ReviewDecide,
            WorkPayload::Repair(_) => WorkKind::Repair,
            WorkPayload::PublicationRetry(_) => WorkKind::PublicationRetry,
            WorkPayload::CicdStageLog { .. } => WorkKind::CicdStageLog,
            WorkPayload::ApproveExternalPlanOverride(_) => WorkKind::ApproveExternalPlanOverride,
            WorkPayload::RecoverExternalReviewInfrastructure(_) => {
                WorkKind::RecoverExternalReviewInfrastructure
            }
        }
    }
}

/// Builds the version-1 RouteKey for a kind's destination.
pub fn route_key(kind: WorkKind) -> Result<RouteKey, WorkError> {
    RouteKey::new(kind.destination(), 1)
        .map_err(|_| WorkError::rejected(500, "invalid_destination"))
}

#[cfg(test)]
#[path = "work_payload_test.rs"]
mod tests;
