//! In-memory test doubles for `forge-work::boot`.

use crate::boot::{
    BootError, WorkExternalRequest, WorkExternalResponse, WorkStoreRequest, WorkStoreResponse,
    EXTERNAL_BINDING, STORE_BINDING,
};
use crate::catalog::{AgentProfile, ProjectCatalog, WorkCatalog};
use crate::decision_requests::{
    ExternalOverrideRequest, ExternalRecoveryRequest, HandoffAuthority, HandoffRequest,
    PlanDecideRequest, PublicationRetryRequest, RepairRequest, ReviewDecideRequest,
};
use crate::port_admission::WorkAdmissionPort;
use crate::port_decision::WorkDecisionPort;
use crate::port_read::WorkReadPort;
use crate::work_error::WorkError;
use crate::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use crate::work_types::{
    ControlOutcome, EventPage, PolicyIdentity, ResultChunk, StageLogView, TaskPage, TaskView,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;

#[path = "memory_ports.rs"]
mod memory_ports;

use forge_core::provider::Factory;
pub use memory_ports::MemoryWorkPorts;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub const MEMORY_GROUP_ID: &str = "forge.work.memory";

/// Helper builders for deterministic in-memory project catalogs.
pub struct FakeCatalog;

impl FakeCatalog {
    pub fn sample_project(alias: &str) -> ProjectCatalog {
        ProjectCatalog {
            alias: alias.to_string(),
            profiles: vec![AgentProfile {
                name: "muse-db-primary".to_string(),
                backend: "muse".to_string(),
                model: "muse".to_string(),
                transport: "db".to_string(),
                modes: vec!["plan".to_string()],
            }],
            recipes: vec![],
            workflow: None,
        }
    }

    pub fn build(aliases: &[&str]) -> WorkCatalog {
        WorkCatalog::new(aliases.iter().map(|a| Self::sample_project(a)).collect())
    }
}

/// Consolidated stub implementing `WorkReadPort`, `WorkAdmissionPort`, and `WorkDecisionPort`.
#[derive(Clone, Copy, Debug, Default)]
pub struct StubPorts;

impl WorkReadPort for StubPorts {
    fn get(&self, _project_alias: &str, _task_id: Uuid) -> Result<TaskView, WorkError> {
        Err(WorkError::store("stub"))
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
        Err(WorkError::store("stub"))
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
    ) -> Result<StageLogView, WorkError> {
        Err(WorkError::store("stub"))
    }
}

impl WorkAdmissionPort for StubPorts {
    fn submit(&self, _request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
        Err(WorkError::store("stub"))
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

/// In-memory `WorkStoreRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct FakeStoreClient {
    tasks: Arc<Mutex<BTreeMap<Uuid, Value>>>,
    failure: Option<String>,
    calls: Arc<AtomicUsize>,
}

impl Default for FakeStoreClient {
    fn default() -> Self {
        Self::ready()
    }
}

impl FakeStoreClient {
    pub fn ready() -> Self {
        Self {
            tasks: Arc::new(Mutex::new(BTreeMap::new())),
            failure: None,
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn failing(message: impl Into<String>) -> Self {
        Self {
            tasks: Arc::new(Mutex::new(BTreeMap::new())),
            failure: Some(message.into()),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn seed_task(&self, id: Uuid, value: Value) {
        self.tasks
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(id, value);
    }

    pub fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl IoClient for FakeStoreClient {
    type Request = WorkStoreRequest;
    type Response = WorkStoreResponse;
    type Error = WorkError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(msg) = &self.failure {
            return Err(WorkError::store(msg));
        }
        let tasks = self.tasks.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            WorkStoreRequest::Ping => Ok(WorkStoreResponse::Ready),
            WorkStoreRequest::GetTask { task_id, .. } => tasks
                .get(&task_id)
                .cloned()
                .map(WorkStoreResponse::Task)
                .ok_or_else(|| WorkError::rejected(404, "not_found")),
            WorkStoreRequest::ListTasks { limit, .. } => {
                let items = tasks
                    .values()
                    .take(limit.max(0) as usize)
                    .cloned()
                    .collect();
                Ok(WorkStoreResponse::Tasks(items))
            }
        }
    }
}

/// In-memory `WorkExternalRequest` `IoClient` double.
#[derive(Clone, Debug)]
pub struct FakeExternalClient {
    overrides: Arc<Mutex<BTreeMap<Uuid, Value>>>,
    failure: Option<String>,
    calls: Arc<AtomicUsize>,
}

impl Default for FakeExternalClient {
    fn default() -> Self {
        Self::ready()
    }
}

impl FakeExternalClient {
    pub fn ready() -> Self {
        Self {
            overrides: Arc::new(Mutex::new(BTreeMap::new())),
            failure: None,
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn failing(message: impl Into<String>) -> Self {
        Self {
            overrides: Arc::new(Mutex::new(BTreeMap::new())),
            failure: Some(message.into()),
            calls: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn seed_override(&self, workflow_id: Uuid, value: Value) {
        self.overrides
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(workflow_id, value);
    }

    pub fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl IoClient for FakeExternalClient {
    type Request = WorkExternalRequest;
    type Response = WorkExternalResponse;
    type Error = WorkError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(msg) = &self.failure {
            return Err(WorkError::store(msg));
        }
        let overrides = self.overrides.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            WorkExternalRequest::Ping => Ok(WorkExternalResponse::Ready),
            WorkExternalRequest::LookupOverride { workflow_id, .. } => Ok(
                WorkExternalResponse::Override(overrides.get(&workflow_id).cloned()),
            ),
        }
    }
}

/// Seed data for `forge-work` upstream memory doubles.
#[derive(Clone, Debug, Default)]
pub struct MemorySeed {
    pub store: FakeStoreClient,
    pub external: FakeExternalClient,
}

#[derive(Clone, Debug)]
pub struct MemoryStoreFactory {
    client: FakeStoreClient,
}

impl Factory<FakeStoreClient> for MemoryStoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<FakeStoreClient, Self::Error> {
        Ok(self.client.clone())
    }
}

#[derive(Clone, Debug)]
pub struct MemoryExternalFactory {
    client: FakeExternalClient,
}

impl Factory<FakeExternalClient> for MemoryExternalFactory {
    type Error = BootError;

    fn create(&self) -> Result<FakeExternalClient, Self::Error> {
        Ok(self.client.clone())
    }
}

/// Cohesive factory bundle satisfying `STORE_BINDING` and `EXTERNAL_BINDING`.
#[derive(Clone, Debug)]
pub struct MemoryFactories {
    pub store: MemoryStoreFactory,
    pub external: MemoryExternalFactory,
}

/// Stage in-memory doubles for `forge.work.store` and `forge.work.external`.
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[STORE_BINDING, EXTERNAL_BINDING],
        &[],
        MemoryFactories {
            store: MemoryStoreFactory { client: seed.store },
            external: MemoryExternalFactory {
                client: seed.external,
            },
        },
    )
    .map_err(BootError::Registration)
}
