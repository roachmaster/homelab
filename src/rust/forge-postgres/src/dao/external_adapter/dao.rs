//! External workflow task reads over owner-scoped transactions.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::Value;
use uuid::Uuid;

use forge_work::external_dto::{validate_external_artifact, ExternalReadiness, ExternalWorkPort};
use forge_work::external_tx::{ExternalTx, ExternalTxFactory};
use forge_work::external_workflow::ExternalWorkflowStore;
use forge_work::work_error::WorkError;

use super::PgExternalTxFactory;

/// work_external.py's ExternalWorkDAO over the external
/// transaction port: managed projects route to the workflow
/// store's admit inside the caller's transaction; the rest
/// go to the forge_external_agent_api functions.
pub struct ExternalWorkDAO {
    owner: String,
    profiles: BTreeSet<String>,
    workflow: Option<Arc<ExternalWorkflowStore>>,
}

impl ExternalWorkDAO {
    pub fn new(
        owner: String,
        profiles: BTreeSet<String>,
        workflow: Option<Arc<ExternalWorkflowStore>>,
    ) -> Self {
        Self {
            owner,
            profiles,
            workflow,
        }
    }

    pub fn workflow(&self) -> Option<&Arc<ExternalWorkflowStore>> {
        self.workflow.as_ref()
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }
}

impl<Tx: ExternalTx> ExternalWorkPort<Tx> for ExternalWorkDAO {
    type Error = WorkError;

    fn profiles(&self) -> &BTreeSet<String> {
        &self.profiles
    }

    fn enqueue(&self, tx: &mut Tx, project_alias: &str, task_id: Uuid) -> Result<Uuid, WorkError> {
        if let Some(flow) = &self.workflow {
            if flow.manages(project_alias) {
                return flow.admit(tx, project_alias, task_id);
            }
        }
        tx.enqueue(project_alias, task_id)
    }

    fn catalogue(&self, tx: &mut Tx) -> Result<Vec<ExternalReadiness>, WorkError> {
        let entries = tx.catalogue()?;
        let list = entries
            .as_array()
            .filter(|list| list.len() <= 256)
            .ok_or_else(|| WorkError::store("Invalid external readiness collection"))?;
        list.iter()
            .map(|entry| ExternalReadiness::from_value(entry).map_err(WorkError::store))
            .collect()
    }

    fn artifact_by_task(
        &self,
        tx: &mut Tx,
        project_alias: &str,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let Some(value) = tx.artifact_by_task(project_alias, task_id)? else {
            return Ok(None);
        };
        validate_external_artifact(&value)
            .map(Some)
            .map_err(WorkError::store)
    }

    fn reconcile(&self, tx: &mut Tx) -> Result<(), WorkError> {
        tx.reconcile_external()
    }
}

/// The F6 composition: the workflow store plus its DAO,
/// sharing one transaction factory (the host binds grant
/// providers and the verification port into the store at
/// construction).
pub struct PgExternalWorkflow {
    pub store: Arc<ExternalWorkflowStore>,
    pub dao: ExternalWorkDAO,
    pub tx_factory: Arc<PgExternalTxFactory>,
}

impl PgExternalWorkflow {
    pub fn new(
        store: Arc<ExternalWorkflowStore>,
        dao: ExternalWorkDAO,
        tx_factory: Arc<PgExternalTxFactory>,
    ) -> Self {
        Self {
            store,
            dao,
            tx_factory,
        }
    }

    /// maintain_external's reconcile half (the coordinator
    /// loop's run_once is the store's own entry). The DAO's
    /// reconcile is a direct forward to the tx, so this
    /// calls it without going through the port trait.
    pub fn maintain_external(&self) -> Result<(), WorkError> {
        self.tx_factory.run(false, &mut |tx| {
            tx.reconcile_external()?;
            Ok(Value::Null)
        })?;
        Ok(())
    }
}
