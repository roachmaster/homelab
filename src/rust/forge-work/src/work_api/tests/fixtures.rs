use super::super::*;
use crate::catalog::WorkCatalog;
use crate::decision_requests::{
    ExternalOverrideRequest, ExternalRecoveryRequest, HandoffAuthority, HandoffRequest,
    PlanDecideRequest, PublicationRetryRequest, RepairRequest, ReviewDecideRequest,
};
use crate::port_admission::WorkAdmissionPort;
use crate::port_decision::WorkDecisionPort;
use crate::port_read::WorkReadPort;
use crate::work_config::{parse_work_config, WorkApiConfig};
use crate::work_error::WorkError;
use crate::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use crate::work_types::{
    ControlOutcome, EventPage, PolicyIdentity, ResultChunk, TaskPage, TaskSummary,
};
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

pub(super) fn summary() -> TaskSummary {
    TaskSummary {
        task_id: Uuid::from_u128(7),
        correlation_id: Uuid::from_u128(8),
        project_alias: "homelab".to_string(),
        base_revision: "a".repeat(40),
        mode: "plan".to_string(),
        agent_profile: "codex-author".to_string(),
        recipe_digest: "b".repeat(64),
        status: "queued".to_string(),
        revision: 1,
        created_at: "2026-11-27T00:00:00Z".to_string(),
        title: None,
        task_kind: "feature".to_string(),
        defect: None,
        filed_defects: Vec::new(),
        workflow_required: None,
        workflow_phase: None,
        updated_at: None,
        workflow_enabled: None,
        delivery: None,
        retry_event: None,
    }
}

pub(super) struct StubPorts;

impl WorkReadPort for StubPorts {
    fn get(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
    ) -> Result<crate::work_types::TaskView, WorkError> {
        Ok(crate::work_types::TaskView {
            summary: summary(),
            projection: json!({"delivery": {"state": "queued"}, "progress": 3}),
        })
    }
    fn list_tasks(
        &self,
        _project_alias: &str,
        _status_filter: Option<&str>,
        _limit: i64,
        _cursor_task_id: Option<Uuid>,
        _delivery_visible: bool,
        _task_kind_filter: Option<&str>,
    ) -> Result<TaskPage, WorkError> {
        Ok(TaskPage {
            items: vec![summary()],
            next_cursor: None,
            scope_counts: None,
        })
    }
    fn events(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
        _after_sequence: i64,
        _limit: i64,
    ) -> Result<EventPage, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn result(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
        _attempt_id: Uuid,
        _cursor: Option<&str>,
        _limit_bytes: i64,
    ) -> Result<ResultChunk, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn cicd_stage_log(
        &self,
        _project_alias: &str,
        _task_id: Uuid,
        _correlation_id: Uuid,
        _action_id: Uuid,
        _stage_id: &str,
        _view: &str,
        _cursor_token: Option<&str>,
        _delivery_enabled: bool,
    ) -> Result<crate::work_types::StageLogView, WorkError> {
        Err(WorkError::store("stub"))
    }
}

impl WorkAdmissionPort for StubPorts {
    fn submit(&self, _request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
        Ok(ControlOutcome {
            receipt_id: Uuid::from_u128(9),
            task: summary(),
            replayed: false,
            recorded_receipt: None,
        })
    }
    fn cancel(&self, _request: &CancelRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn accept(&self, _request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn resume(&self, _request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn policy_identity(
        &self,
        _project_alias: &str,
        _kind: &str,
        _snapshot: &Value,
    ) -> Result<PolicyIdentity, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn policy_drifted(&self, _workflow_id: Uuid, _snapshot: &Value) -> Result<bool, WorkError> {
        Err(WorkError::store("stub"))
    }
}

impl WorkDecisionPort for StubPorts {
    fn plan_decide(&self, _request: &PlanDecideRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn review_decide(&self, _request: &ReviewDecideRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn handoff_author(
        &self,
        _request: &HandoffRequest,
        _authority: &HandoffAuthority,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn repair(&self, _request: &RepairRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn publication_retry(
        &self,
        _request: &PublicationRetryRequest,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn approve_external_plan_override(
        &self,
        _request: &ExternalOverrideRequest,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
    fn recover_external_review_infrastructure(
        &self,
        _request: &ExternalRecoveryRequest,
    ) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
    }
}

pub(super) struct StubCatalog;

impl WorkCatalogPort for StubCatalog {
    fn catalog(&self, _config: &WorkApiConfig) -> Result<Value, WorkError> {
        Ok(json!({"projects": [], "profiles": []}))
    }
}

pub(super) fn service() -> WorkApiService {
    let config = parse_work_config(&json!({
        "owner": "forge-owner",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
            },
        },
    }))
    .expect("config");
    let stub = Arc::new(StubPorts);
    WorkApiService::new(
        config,
        stub.clone(),
        stub.clone(),
        stub,
        Arc::new(StubCatalog),
        WorkCatalog::new(vec![]),
        None,
        None,
        Arc::new(NoPolicyIdentity),
    )
    .expect("service")
}

pub(super) fn headers(destination: &str) -> Vec<(String, String)> {
    vec![
        ("Forge-Envelope-Version".to_string(), "1".to_string()),
        ("Forge-Contract-Version".to_string(), "1".to_string()),
        ("Forge-Destination".to_string(), destination.to_string()),
        ("Forge-Request-Id".to_string(), "req-1".to_string()),
    ]
}

pub(super) fn submit_body() -> Value {
    json!({
        "kind": "work_submit",
        "request_id": "req-1",
        "project_alias": "homelab",
        "base_revision": "a".repeat(40),
        "mode": "plan",
        "agent_profile": "codex-author",
        "prompt": "do it",
        "acceptance_criteria": "done",
        "idempotency_key": "key-1",
    })
}

pub(super) fn decode_body(kind: &str, extra: Value) -> Value {
    let mut map = json!({
        "kind": kind,
        "request_id": "req-1",
        "project_alias": "homelab",
    });
    map.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    map
}

pub(super) fn invalid() -> WorkError {
    WorkError::rejected(400, "invalid_request")
}
