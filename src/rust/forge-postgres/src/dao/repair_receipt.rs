//! Reads the immutable queued receipt bound to a repair admission.

use crate::io_client::StatementProvider;
use crate::tx::Tx;
use crate::work_common::work_err;
use forge_work::WorkError;
use serde_json::Value;
use std::sync::Arc;
use uuid::Uuid;

pub(crate) struct RepairReceiptDao {
    statements: Arc<dyn StatementProvider>,
    owner: String,
}

impl RepairReceiptDao {
    pub(crate) fn new(statements: Arc<dyn StatementProvider>, owner: String) -> Self {
        Self { statements, owner }
    }

    pub(crate) fn queued(&self, project: &str, task: Uuid, key: &str) -> Result<Value, WorkError> {
        let mut reader = self.statements.acquire().map_err(work_err)?;
        Tx::new(reader.as_mut()).call_json(
            "SELECT e.payload FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON (t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id) WHERE e.owner_id=$1 AND e.project_alias=$2 AND e.task_id=$3 AND e.sequence=1 AND e.event_kind='queued' AND t.idempotency_key=$4",
            &[&self.owner, &project, &task, &key],
        )
        .map_err(work_err)?
        .ok_or_else(|| WorkError::store("Repair admission queued receipt unavailable"))
    }
}
