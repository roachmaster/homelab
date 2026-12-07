use serde_json::Value;
use uuid::Uuid;

use crate::work_error::WorkError;
use crate::workflow_tx::{WorkflowTx, WorkflowTxFactory};

use super::state::ScriptedTx;

pub(crate) struct ScriptedTxFactory(pub ScriptedTx);

impl WorkflowTxFactory for ScriptedTxFactory {
    fn run(
        &self,
        _read_only: bool,
        body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let mut tx = self.0.clone();
        body(&mut tx)
    }
    fn native_timeout_candidates(&self, _: bool, _: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(self.0.native_timeout_candidates.clone())
    }
    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn handoff_candidates(
        &self,
        _: &[String],
        _: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn handoff_available(&self) -> Result<bool, WorkError> {
        Ok(false)
    }
    fn superseding_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn feedback_recovery_candidates(&self, _: &[String]) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError> {
        Ok(vec![])
    }
}
