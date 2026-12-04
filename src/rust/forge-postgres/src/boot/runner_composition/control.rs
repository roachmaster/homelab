//! Routes native and external workflow requests to the runner thread.

use std::rc::Rc;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use uuid::Uuid;

use forge_work::external_workflow::ExternalWorkflowStore;
use forge_work::owner_control::OwnerControlProvider;
use forge_work::reviewer_correction::{ReviewerCorrectionProvider, ReviewerCorrectionResume};
use forge_work::work_api::{
    ExternalControlPort, NativeControlPort, WorkApiService, WorkResume, WorkReviewDecide,
};
use forge_work::work_error::WorkError;
use forge_work::workflow::{ExternalWorkflowHook, RunOnceHook};
use forge_work::workflow_factory::WorkflowCoordinatorFactory;

use crate::external_adapter::PgExternalTxFactory;

use super::hooks::{
    build_delivery_repair, build_external_store, build_workflow_store, ExternalMaintenance,
    ExternalPass, RepairPass, WorkflowThreadStart,
};

// ---------------------------------------------------------------------
// Workflow-thread control channel
//
// The workflow store, the external workflow store and the
// coordinator are single-threaded by construction (their hook
// and grant slots are RefCells and their catalog/tx trait
// objects carry no Send bound), exactly the state Python shares
// under the GIL. The Rust host therefore owns them on one
// workflow thread; the API's native/external control ports are
// channel adapters that hand the command to that thread and
// wait for its reply.
// ---------------------------------------------------------------------

pub(super) type Reply<T> = std::sync::mpsc::Sender<Result<T, WorkError>>;

pub(super) enum ControlRequest {
    NativeResume(WorkResume, Reply<Option<Value>>),
    NativeReviewDecide(WorkReviewDecide, Reply<Option<Value>>),
    ExternalCancel {
        project_alias: String,
        task_id: Uuid,
        expected_revision: i64,
        idempotency_key: String,
        actor: forge_work::work_actors::Actor,
        reply: Reply<Option<Value>>,
    },
    ExternalForbid {
        project_alias: String,
        task_id: Uuid,
        reply: Reply<()>,
    },
}

fn send_request<T>(
    sender: &std::sync::mpsc::Sender<ControlRequest>,
    request: ControlRequest,
    receiver: std::sync::mpsc::Receiver<Result<T, WorkError>>,
) -> Result<T, WorkError> {
    sender
        .send(request)
        .map_err(|_| WorkError::store("workflow thread unavailable"))?;
    receiver
        .recv()
        .map_err(|_| WorkError::store("workflow thread unavailable"))?
}

pub struct ChannelNativeControl {
    pub(super) sender: std::sync::mpsc::Sender<ControlRequest>,
    pub(super) owner: String,
}

impl NativeControlPort for ChannelNativeControl {
    fn resume(&self, command: &WorkResume) -> Result<Option<Value>, WorkError> {
        let (reply, receiver) = std::sync::mpsc::channel();
        send_request(
            &self.sender,
            ControlRequest::NativeResume(command.clone(), reply),
            receiver,
        )
    }

    fn review_decide(&self, command: &WorkReviewDecide) -> Result<Option<Value>, WorkError> {
        let _ = &self.owner;
        let (reply, receiver) = std::sync::mpsc::channel();
        send_request(
            &self.sender,
            ControlRequest::NativeReviewDecide(command.clone(), reply),
            receiver,
        )
    }
}

pub struct ChannelExternalControl {
    pub(super) sender: std::sync::mpsc::Sender<ControlRequest>,
}

impl ExternalControlPort for ChannelExternalControl {
    fn cancel(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        idempotency_key: &str,
        actor: &forge_work::work_actors::Actor,
    ) -> Result<Option<Value>, WorkError> {
        let (reply, receiver) = std::sync::mpsc::channel();
        send_request(
            &self.sender,
            ControlRequest::ExternalCancel {
                project_alias: project_alias.to_string(),
                task_id,
                expected_revision,
                idempotency_key: idempotency_key.to_string(),
                actor: actor.clone(),
                reply,
            },
            receiver,
        )
    }

    fn forbid_manual_control(&self, project_alias: &str, task_id: Uuid) -> Result<(), WorkError> {
        let (reply, receiver) = std::sync::mpsc::channel();
        send_request(
            &self.sender,
            ControlRequest::ExternalForbid {
                project_alias: project_alias.to_string(),
                task_id,
                reply,
            },
            receiver,
        )
    }
}

// ---------------------------------------------------------------------
// Workflow store builder (WorkflowStoreFactory's composition)
// ---------------------------------------------------------------------

pub(super) fn workflow_thread_main(
    start: WorkflowThreadStart,
    service: Arc<WorkApiService>,
    stop: Arc<std::sync::atomic::AtomicBool>,
) -> Result<(), WorkError> {
    let WorkflowThreadStart {
        config,
        pg,
        receiver,
    } = start;
    let external_store =
        build_external_store(&config, crate::boot::native_transactions(pg.clone()))?;
    let workflow_store = build_workflow_store(&config, &pg)?;
    let correction = Rc::new(ReviewerCorrectionProvider::new(Rc::clone(&workflow_store)));
    let owner_control = OwnerControlProvider::new(workflow_store, Some(correction));
    let external_maintenance: Option<Box<dyn RunOnceHook>> =
        if config.profiles.iter().any(|p| p.is_external()) {
            Some(Box::new(ExternalMaintenance {
                factory: PgExternalTxFactory::new(
                    crate::boot::native_transactions(pg.clone()),
                    config.owner.clone(),
                ),
            }))
        } else {
            None
        };
    let external_workflow: Option<Box<dyn ExternalWorkflowHook>> =
        external_store.as_ref().map(|store| {
            Box::new(ExternalPass {
                store: Rc::clone(store),
            }) as Box<dyn ExternalWorkflowHook>
        });
    let delivery_repair: Option<Box<dyn ExternalWorkflowHook>> =
        if config.delivery_repair_projects.is_empty() {
            None
        } else {
            Some(Box::new(RepairPass {
                consumer: Mutex::new(build_delivery_repair(&config, &pg, &service)?),
            }))
        };
    let coordinator = WorkflowCoordinatorFactory {
        store: build_workflow_store(&config, &pg)?,
        worker_id: "workflow-coordinator".to_string(),
        interval_seconds: 30,
        external_maintenance,
        external_workflow,
        delivery_repair,
    }
    .create();
    let owner = config.owner.clone();
    while !stop.load(std::sync::atomic::Ordering::SeqCst) {
        while let Ok(request) = receiver.try_recv() {
            handle_control(request, &owner_control, external_store.as_deref(), &owner);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs_f64())
            .unwrap_or(0.0);
        let busy = coordinator.run_once(now).unwrap_or(false);
        if !busy {
            match receiver.recv_timeout(std::time::Duration::from_millis(250)) {
                Ok(request) => {
                    handle_control(request, &owner_control, external_store.as_deref(), &owner)
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }
    Ok(())
}

pub(super) fn handle_control(
    request: ControlRequest,
    owner_control: &OwnerControlProvider,
    external_store: Option<&ExternalWorkflowStore>,
    owner: &str,
) {
    match request {
        ControlRequest::NativeResume(command, reply) => {
            let result = owner_control.resume(&ReviewerCorrectionResume {
                project_alias: command.project_alias.clone(),
                task_id: command.task_id,
                expected_revision: command.expected_revision,
                agent_profile: command.agent_profile.clone(),
                reconciliation_receipt_id: command.reconciliation_receipt_id,
                idempotency_key: command.idempotency_key.clone(),
                note: command.note.clone(),
            });
            let _ = reply.send(result);
        }
        ControlRequest::NativeReviewDecide(command, reply) => {
            let result = (|| {
                let decision =
                    forge_work::decision_requests::ReviewDecision::parse(&command.decision)
                        .ok_or_else(|| WorkError::rejected(400, "invalid_request"))?;
                owner_control.review_decide(&forge_work::decision_requests::ReviewDecideRequest {
                    project_alias: command.project_alias.clone(),
                    task_id: command.task_id,
                    expected_revision: command.expected_revision,
                    review_id: command.review_id,
                    decision,
                    agent_profile: Some(command.agent_profile.clone()),
                    note: command.note.clone(),
                    idempotency_key: command.idempotency_key.clone(),
                    findings: command.findings.clone(),
                    verified_finding_ids: command.verified_finding_ids.clone(),
                    recipe_digest: None,
                    actor: forge_work::work_actors::Actor::new(
                        forge_work::work_actors::ActorKind::Operator,
                        owner.to_string(),
                    ),
                })
            })();
            let _ = reply.send(result);
        }
        ControlRequest::ExternalCancel {
            project_alias,
            task_id,
            expected_revision,
            idempotency_key,
            actor,
            reply,
        } => {
            let result = match external_store {
                Some(store) => store.cancel(
                    &project_alias,
                    task_id,
                    expected_revision,
                    &idempotency_key,
                    Some(&actor),
                    None,
                ),
                None => Ok(None),
            };
            let _ = reply.send(result);
        }
        ControlRequest::ExternalForbid {
            project_alias,
            task_id,
            reply,
        } => {
            let result = match external_store {
                Some(store) => store.forbid_manual_control(&project_alias, task_id),
                None => Ok(()),
            };
            let _ = reply.send(result);
        }
    }
}
