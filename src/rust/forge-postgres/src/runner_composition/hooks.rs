use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use uuid::Uuid;

use forge_work::external_workflow::ExternalWorkflowStore;
use forge_work::flow_config::ExternalWorkflowPolicy;
use forge_work::model_route::ExecutionPolicyProvider;
use forge_work::work_api::WorkApiService;
use forge_work::work_config::WorkApiConfig;
use forge_work::work_error::WorkError;
use forge_work::workflow::{ExternalWorkflowHook, RunOnceHook};
use forge_work::workflow_factory::WorkflowStoreFactory;

use crate::client::PgSession;
use crate::config::PgConfig;
use crate::external_adapter::PgExternalTxFactory;
use crate::factory::PgSessionFactory;
use crate::work_common::work_err;
use crate::workflow_adapter::PgWorkflowTxFactory;
use crate::workflow_decision::PgWorkflowDecisions;

use super::control::{workflow_thread_main, ControlRequest};
use super::{coordinator_config, pg_work_store};

pub(super) fn pg_workflow_tx_factory(
    config: &WorkApiConfig,
    pg: &PgConfig,
) -> Result<PgWorkflowTxFactory, WorkError> {
    PgWorkflowTxFactory::new(
        PgSessionFactory::new(pg.clone()),
        config.owner.clone(),
        config.allowed_projects.clone(),
    )
    .with_transitions(pg_work_store(config, pg)?)
}

pub(super) fn build_workflow_store(
    config: &WorkApiConfig,
    pg: &PgConfig,
) -> Result<Rc<forge_work::workflow::WorkflowStore>, WorkError> {
    let handoff = forge_work::agent_handoff::AgentHandoffProvider::new(
        Box::new(pg_workflow_tx_factory(config, pg)?),
        Box::new(config.clone()),
        Box::new(forge_work::work_config::native_policy_matches),
        config.owner.clone(),
    );
    let execution_policy = ExecutionPolicyProvider::new(
        Box::new(config.clone()),
        Box::new(pg_workflow_tx_factory(config, pg)?),
        Box::new(forge_work::work_config::native_policy_matches),
        config.owner.clone(),
        Box::new(handoff),
    );
    let store_factory = WorkflowStoreFactory {
        config: coordinator_config(config),
        catalog: Box::new(config.clone()),
        tx_factory: Box::new(pg_workflow_tx_factory(config, pg)?),
        decisions: Box::new(PgWorkflowDecisions::new(pg_work_store(config, pg)?)),
        native_policy_matches: Box::new(forge_work::work_config::native_policy_matches),
        retry_events_enabled: true,
        execution_policy: Some(Box::new(execution_policy)),
    };
    Ok(store_factory.create())
}

// ---------------------------------------------------------------------
// Delivery repair composition (thread-local)
// ---------------------------------------------------------------------

struct RepairSnapshots {
    config: WorkApiConfig,
}

impl forge_work_publication::delivery_repair::RepairSnapshotsPort for RepairSnapshots {
    fn native_snapshot(
        &mut self,
        policy: &forge_work::workflow_policy::ProjectWorkflowPolicy,
        repair_policy: &Value,
    ) -> Result<Value, WorkError> {
        policy.snapshot(
            &self.config,
            repair_policy,
            &forge_work::work_config::native_policy_matches,
        )
    }

    fn external_snapshot(&mut self, policy: &ExternalWorkflowPolicy) -> Result<Value, WorkError> {
        policy
            .snapshot(&self.config, &self.config.native_policy_ref())
            .map_err(WorkError::store)
    }
}

pub(super) struct RepairSubmit {
    pub(super) service: Arc<WorkApiService>,
    pub(super) pg: PgConfig,
}

impl forge_work_publication::delivery_repair::RepairSubmitPort for RepairSubmit {
    fn submit(
        &mut self,
        submit: &forge_work_publication::delivery_repair::RepairSubmit,
    ) -> Result<Value, WorkError> {
        let command = forge_work::work_api::WorkSubmit {
            delivery_admission: submit
                .delivery_admission
                .as_ref()
                .map(forge_work::work_requests::DeliveryAdmission::from_value)
                .transpose()?,
            project_alias: submit.project_alias.clone(),
            base_revision: submit.base_revision.clone(),
            mode: submit.mode.clone(),
            agent_profile: submit.agent_profile.clone(),
            prompt: submit.prompt.clone(),
            acceptance_criteria: submit.acceptance_criteria.clone(),
            idempotency_key: submit.idempotency_key.clone(),
            auto_repair: submit.auto_repair,
            workflow_policy_digest: submit.workflow_policy_digest.clone(),
            workflow_policy_id: submit.workflow_policy_id,
            task_kind: "feature".to_string(),
            defect: None,
        };
        let correlation = Uuid::new_v4().to_string();
        let (_, body) = self.service.dispatch(
            forge_work::work_api::WorkDestination::Submit,
            &correlation,
            forge_work::work_api::WorkCommand::Submit(command),
            None,
        )?;
        // The public V1 response intentionally omits private audit fields.
        // The ready port must finish with the immutable queued receipt that
        // the same admission transaction already bound to this operation.
        let task = body["event"]["task_id"]
            .as_str()
            .and_then(|text| Uuid::parse_str(text).ok())
            .ok_or_else(|| WorkError::store("Repair admission returned no task"))?;
        let mut session = PgSession::connect(self.pg.clone()).map_err(work_err)?;
        session
            .call_json(
                "SELECT e.payload FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON (t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id) WHERE e.owner_id=$1 AND e.project_alias=$2 AND e.task_id=$3 AND e.sequence=1 AND e.event_kind='queued' AND t.idempotency_key=$4",
                &[&self.pg.owner, &submit.project_alias, &task, &submit.idempotency_key],
            )
            .map_err(work_err)?
            .ok_or_else(|| WorkError::store("Repair admission queued receipt unavailable"))
    }
}

pub(super) fn build_delivery_repair(
    config: &WorkApiConfig,
    pg: &PgConfig,
    service: &Arc<WorkApiService>,
) -> Result<forge_work_publication::delivery_repair::DeliveryRepairConsumer, WorkError> {
    let repair_config = forge_work_publication::delivery_repair::DeliveryRepairConfig {
        delivery_enabled: config.delivery_enabled,
        delivery_repair_projects: config.delivery_repair_projects.iter().cloned().collect(),
        project_workflows: config
            .project_workflows
            .iter()
            .map(|(project, policy)| {
                (
                    project.clone(),
                    config
                        .delivery_repair_workflow(project)
                        .unwrap_or_else(|| policy.clone()),
                )
            })
            .collect(),
        external_workflows: config.external_workflows.clone(),
        profiles: config
            .profiles
            .iter()
            .map(|profile| (profile.alias.clone(), profile.execution_enabled))
            .collect(),
        repair_policy: config.repair_policy.clone(),
    };
    let store = crate::delivery_repair_adapter::PgDeliveryRepairStore::connect(pg.clone())
        .map_err(work_err)?;
    forge_work_publication::delivery_repair::DeliveryRepairConsumer::new(
        repair_config,
        Box::new(RepairSnapshots {
            config: config.clone(),
        }),
        Box::new(store),
        Box::new(RepairSubmit {
            service: Arc::clone(service),
            pg: pg.clone(),
        }),
        "delivery-repair",
    )
    .map_err(WorkError::store)
}

// ---------------------------------------------------------------------
// The workflow thread
// ---------------------------------------------------------------------

pub(super) struct ExternalMaintenance {
    pub(super) factory: PgExternalTxFactory,
}

impl RunOnceHook for ExternalMaintenance {
    fn run_once(&self) -> Result<(), WorkError> {
        use forge_work::external_tx::ExternalTxFactory as _;
        self.factory.run(false, &mut |tx| {
            tx.reconcile_external()?;
            Ok(Value::Null)
        })?;
        Ok(())
    }
}

pub(super) struct ExternalPass {
    pub(super) store: Rc<ExternalWorkflowStore>,
}

impl ExternalWorkflowHook for ExternalPass {
    fn run_once(&self) -> Result<bool, WorkError> {
        self.store.run_once()
    }
}

pub(super) struct RepairPass {
    pub(super) consumer: Mutex<forge_work_publication::delivery_repair::DeliveryRepairConsumer>,
}

impl ExternalWorkflowHook for RepairPass {
    fn run_once(&self) -> Result<bool, WorkError> {
        let mut consumer = self
            .consumer
            .lock()
            .map_err(|_| WorkError::store("delivery repair lock"))?;
        consumer.run_once()
    }
}

/// Everything the workflow thread needs, handed over after the
/// API service exists (the delivery-repair submit port calls
/// back into it).
pub struct WorkflowThreadStart {
    pub(super) config: WorkApiConfig,
    pub(super) pg: PgConfig,
    pub(super) receiver: std::sync::mpsc::Receiver<ControlRequest>,
}

impl WorkflowThreadStart {
    /// Python's WorkflowCoordinator defaults.
    pub fn interval_seconds(&self) -> u64 {
        30
    }

    pub fn spawn(
        self,
        service: Arc<WorkApiService>,
        stop: Arc<std::sync::atomic::AtomicBool>,
    ) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            if let Err(error) = workflow_thread_main(self, service, stop) {
                eprintln!("workflow thread failed to start: {error}");
            }
        })
    }
}

pub(crate) fn build_external_store(
    config: &WorkApiConfig,
    pg: &PgConfig,
) -> Result<Option<Rc<ExternalWorkflowStore>>, WorkError> {
    if config.external_workflows.is_empty() {
        return Ok(None);
    }
    let tx_factory = Arc::new(PgExternalTxFactory::new(
        PgSessionFactory::new(pg.clone()),
        config.owner.clone(),
    ));
    let profiles: BTreeMap<String, forge_work::external_workflow::ExternalProfileInfo> = config
        .profiles
        .iter()
        .filter(|profile| profile.is_external())
        .map(|profile| {
            (
                profile.alias.clone(),
                forge_work::external_workflow::ExternalProfileInfo {
                    execution_enabled: profile.execution_enabled,
                    branch: Some(profile.branch.clone()),
                },
            )
        })
        .collect();
    let policies: BTreeMap<String, ExternalWorkflowPolicy> =
        config.external_workflows.iter().cloned().collect();
    Ok(Some(Rc::new(ExternalWorkflowStore::new(
        config.owner.clone(),
        policies,
        Arc::new(config.clone()),
        config.native_policy_ref(),
        tx_factory,
        profiles,
        config.identity_protocol.clone(),
        true,
        None,
        None,
        None,
    ))))
}
