//! Typed reconciler lease and repair calls.

use crate::dao::DatabaseSession;
use crate::error::AdapterError;
use serde_json::Value;
use uuid::Uuid;

fn req_str(payload: &Value, field: &str) -> Result<String, AdapterError> {
    payload
        .get(field)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| AdapterError::Protocol(format!("{field} missing")))
}

fn req_uuid(payload: &Value, field: &str) -> Result<Uuid, AdapterError> {
    let text = req_str(payload, field)?;
    Uuid::parse_str(&text).map_err(|_| AdapterError::Protocol(format!("{field} invalid")))
}

/// One pending reconciliation: the recovery scope the reconciler may
/// act on. Mirrors the required keys of the Python _recovery check
/// (work_worker.py): trusted recovery carries no old writer token,
/// prompt, or execution authority - only the scope identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryLease {
    pub owner_id: String,
    pub task_id: Uuid,
    pub project_alias: String,
    pub base_revision: String,
    pub attempt_id: Uuid,
    pub worker_id: String,
    pub incarnation: Uuid,
    pub unit_name: String,
}

impl RecoveryLease {
    pub fn from_json(payload: &Value) -> Result<RecoveryLease, AdapterError> {
        Ok(RecoveryLease {
            owner_id: req_str(payload, "owner_id")?,
            task_id: req_uuid(payload, "task_id")?,
            project_alias: req_str(payload, "project_alias")?,
            base_revision: req_str(payload, "base_revision")?,
            attempt_id: req_uuid(payload, "attempt_id")?,
            worker_id: req_str(payload, "worker_id")?,
            incarnation: req_uuid(payload, "incarnation")?,
            unit_name: req_str(payload, "unit_name")?,
        })
    }
}

pub struct ReconcilerApi {
    session: DatabaseSession,
}

impl ReconcilerApi {
    /// Create a new ReconcilerApi instance.
    pub fn new(session: DatabaseSession) -> Self {
        ReconcilerApi { session }
    }

    /// Expire leases and return the number of leases expired.
    pub fn expire_leases(&mut self) -> Result<i32, AdapterError> {
        Ok(self
            .session
            .call_scalar::<i32>("SELECT forge_coding_reconciler_api.expire_leases()", &[])?
            .unwrap_or(0))
    }

    /// Get pending reconciliations up to the specified limit, decoded
    /// as recovery leases. (A NULL payload reads as an empty list: the
    /// SQL function's own contract returns an array.)
    pub fn pending_reconciliations(
        &mut self,
        limit: i32,
    ) -> Result<Vec<RecoveryLease>, AdapterError> {
        if !(1..=64).contains(&limit) {
            return Err(AdapterError::Protocol("Invalid limit".to_string()));
        }
        let payload = self.session.call_json(
            "SELECT forge_coding_reconciler_api.pending_reconciliations($1)",
            &[&limit],
        )?;
        let Some(Value::Array(items)) = payload else {
            return Ok(Vec::new());
        };
        items.iter().map(RecoveryLease::from_json).collect()
    }

    /// Reconciles one recovered lease: the workspace digest plus the
    /// stop proof for its scope (forge_coding_reconciler_api.reconcile;
    /// returns the reconciliation outcome as text).
    pub fn reconcile(
        &mut self,
        lease: &RecoveryLease,
        workspace_digest: &str,
        stop_proof: &crate::worker::StopProof,
    ) -> Result<String, AdapterError> {
        let proof_json = stop_proof.to_json();
        self.session
            .call_text(
                "SELECT forge_coding_reconciler_api.reconcile($1, $2, $3, $4)::text",
                &[
                    &lease.task_id,
                    &lease.attempt_id,
                    &workspace_digest,
                    &proof_json,
                ],
            )?
            .ok_or_else(|| AdapterError::Protocol("reconcile returned no row".to_string()))
    }

    /// Shared parameterized JSON call for the branch surface
    /// (branch.rs), whose methods take varying argument lists.
    pub(crate) fn call_json_params(
        &mut self,
        select: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<Option<Value>, AdapterError> {
        self.session.call_json(select, params)
    }

    /// Shared parameterized boolean call for the review
    /// surface (review_store.rs).
    pub(crate) fn call_bool_params(
        &mut self,
        select: &str,
        params: &[&(dyn tokio_postgres::types::ToSql + Sync)],
    ) -> Result<bool, AdapterError> {
        self.session.call_bool(select, params)
    }

    /// Check if post-merge is available for the given owner.
    pub fn post_merge_available(&mut self, owner: &str) -> Result<bool, AdapterError> {
        self.session.call_bool(
            "SELECT forge_coding_reconciler_api.post_merge_available($1)",
            &[&owner],
        )
    }

    /// Retry event resolve open scope for the given project, scope kind, and scope ID.
    pub fn retry_event_resolve_open_scope(
        &mut self,
        project: &str,
        scope_kind: &str,
        scope_id: Uuid,
    ) -> Result<i32, AdapterError> {
        Ok(self
            .session
            .call_scalar::<i32>(
                "SELECT forge_coding_reconciler_api.retry_event_resolve_open_scope($1, $2, $3)",
                &[&project, &scope_kind, &scope_id],
            )?
            .unwrap_or(0))
    }
}

#[cfg(test)]
#[path = "tests/reconciler.rs"]
mod tests;
