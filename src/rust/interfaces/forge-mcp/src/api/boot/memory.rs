//! In-memory boot clients and registrar for `forge-mcp`.

use super::{BootError, ClientFactory, Factories, MISSION_CONTROL_BINDING};
use crate::contract::{
    DrivePacketReceipt, EventView, McError, McRequest, McResponse, WorkView, WorkflowView,
};
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub const MEMORY_GROUP_ID: &str = "forge.mcp.memory";

#[derive(Default, Debug)]
struct State {
    works: BTreeMap<String, WorkView>,
    workflows: BTreeMap<String, WorkflowView>,
    events: Vec<EventView>,
}

/// In-memory `IoClient` double implementing the Mission Control contract.
#[derive(Clone, Default, Debug)]
pub struct FakePort {
    state: Arc<Mutex<State>>,
}

impl FakePort {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn seed_work(&self, view: WorkView) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .works
            .insert(view.task_id.clone(), view);
    }

    pub fn seed_workflow(&self, view: WorkflowView) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .workflows
            .insert(view.workflow_id.clone(), view);
    }

    pub fn seed_event(&self, event: EventView) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .events
            .push(event);
    }
}

impl IoClient for FakePort {
    type Request = McRequest;
    type Response = McResponse;
    type Error = McError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match request {
            McRequest::WorkGet { task_id } => state
                .works
                .get(&task_id)
                .cloned()
                .map(McResponse::Work)
                .ok_or_else(|| McError::NotFound {
                    what: format!("task {task_id}"),
                }),
            McRequest::WorkflowGet { workflow_id } => state
                .workflows
                .get(&workflow_id)
                .cloned()
                .map(McResponse::Workflow)
                .ok_or_else(|| McError::NotFound {
                    what: format!("workflow {workflow_id}"),
                }),
            McRequest::EventsList { limit } => Ok(McResponse::Events(
                state.events.iter().take(limit as usize).cloned().collect(),
            )),
            McRequest::WorkSubmit(submit) => Ok(McResponse::Submitted {
                task_id: format!("task-{}", submit.idempotency_key),
            }),
            McRequest::WorkCancel { task_id, .. } => Ok(McResponse::Cancelled { task_id }),
            McRequest::Decide(decide) => Ok(McResponse::Decided {
                task_id: decide.task_id,
            }),
            McRequest::DrivePacketNotify(notify) => {
                Ok(McResponse::DrivePacketNotified(DrivePacketReceipt {
                    correlation_id: format!("corr-{}", notify.idempotency_key),
                    sub_event_id: format!("ev-{}", notify.idempotency_key),
                    project_alias: notify.project_alias,
                    packet_kind: notify.packet_kind.as_str().into(),
                    current_stage: format!("drive.{}", notify.packet_kind.as_str()),
                    assigned_queue: "mac.drive.ingest".into(),
                    manifest_sha256: notify.packet_sha256,
                    status: "queued".into(),
                    sequence: 1,
                }))
            }
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct MemorySeed {
    pub port: FakePort,
}

/// Stage `FakePort` under `MISSION_CONTROL_BINDING` (`requires: &[]`).
pub fn register(seed: MemorySeed) -> Result<PreparedGroup<Factories<FakePort>>, BootError> {
    PreparedGroup::new(
        MEMORY_GROUP_ID,
        &[MISSION_CONTROL_BINDING],
        &[],
        Factories {
            mission_control: ClientFactory {
                client: seed.port,
                fail_on_create: false,
            },
        },
    )
    .map_err(BootError::Registration)
}
