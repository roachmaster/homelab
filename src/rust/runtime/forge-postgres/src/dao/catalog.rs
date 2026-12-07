//! Prepared database reads for the workflow catalog.

use crate::io_client::{DatabaseRow, StatementClient, StatementProvider};
use crate::tx::Tx;
use crate::work_common::work_err;
use forge_work::WorkError;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

pub(crate) struct CatalogDao {
    statements: Arc<dyn StatementProvider>,
}

impl CatalogDao {
    pub(crate) fn new(statements: Arc<dyn StatementProvider>) -> Self {
        Self { statements }
    }

    pub(crate) fn acquire(&self) -> Result<Box<dyn StatementClient>, WorkError> {
        self.statements
            .acquire()
            .map_err(|error| WorkError::store(format!("catalog session: {error}")))
    }

    pub(crate) fn external_readiness(&self, owner: &str) -> Result<Option<Value>, WorkError> {
        let mut session = self.acquire()?;
        Tx::new(session.as_mut())
            .call_json(
                "SELECT forge_external_agent_api.catalogue($1) AS entries",
                &[&owner],
            )
            .map_err(work_err)
    }
}

pub(crate) fn worker_readiness(
    session: &mut Tx<'_, '_>,
    owner: &str,
    freshness_seconds: f64,
) -> Result<Vec<DatabaseRow>, WorkError> {
    session.query_rows(
        "SELECT worker_id, policy_digest, projects, profiles, observed_at, (observed_at >= clock_timestamp() - make_interval(secs => $2)) AS is_fresh FROM forge_agent.coding_worker_readiness WHERE owner_id = $1 ORDER BY observed_at DESC, worker_id ASC",
        &[&owner, &freshness_seconds],
    ).map_err(work_err)
}

pub(crate) fn merged_projects(
    session: &mut Tx<'_, '_>,
    owner: &str,
) -> Result<Vec<DatabaseRow>, WorkError> {
    session.query_rows(
        "SELECT DISTINCT ON (a.project_alias) a.project_alias, a.finish_receipt->'receipt'->>'merge_commit' AS merge_commit FROM forge_agent.coding_workflow_actions a JOIN forge_agent.coding_workflows w USING (workflow_id) WHERE a.owner_id = $1 AND a.kind = 'merge' AND a.status = 'completed' AND a.finish_receipt->>'status' = 'merged' AND a.finish_receipt->'receipt'->>'merge_commit' = a.intent->>'merge_commit' AND w.phase = 'completed' ORDER BY a.project_alias, a.updated_at DESC, a.action_id DESC",
        &[&owner],
    ).map_err(work_err)
}

pub(crate) fn delivery_head(
    session: &mut Tx<'_, '_>,
    project: &str,
) -> Result<Option<String>, WorkError> {
    let value = session
        .call_json(
            "SELECT forge_agent.delivery_project_head($1) AS value",
            &[&project],
        )
        .map_err(work_err)?
        .unwrap_or(Value::Null);
    Ok(value
        .get("commit_sha")
        .and_then(Value::as_str)
        .map(str::to_string))
}

pub(crate) fn delivery_projection(
    session: &mut Tx<'_, '_>,
    project: &str,
    retry_events: bool,
) -> Result<Option<Value>, WorkError> {
    let function = if retry_events {
        "delivery_retry_projection"
    } else {
        "delivery_projection"
    };
    let sql = format!("SELECT forge_agent.{function}($1, $2) AS value");
    let task: Option<Uuid> = None;
    Ok(session
        .call_json(&sql, &[&project, &task])
        .map_err(work_err)?
        .filter(|value| !value.is_null()))
}

pub(crate) fn branch_rows(
    session: &mut Tx<'_, '_>,
    owner: &str,
    projects: &[String],
) -> Result<Vec<DatabaseRow>, WorkError> {
    let has_table = session.call_bool(
        "SELECT to_regclass('forge_agent.agent_branch_state') IS NOT NULL AND has_table_privilege(current_user, 'forge_agent.agent_branch_state', 'SELECT') AS has_table",
        &[],
    ).map_err(work_err)?;
    if !has_table {
        return Ok(Vec::new());
    }
    session.query_rows(
        "SELECT project_alias, agent_profile, branch_name, branch_scope, head_commit_sha, fetched_main_sha, fetched_main_at, sync_status, conflict_paths, cache_status, cache_updated_at, last_task_id, last_correlation_id, reservation_status, active_scope_kind, active_scope_id, active_root_task_id, active_task_id, active_pr_url, reservation_epoch, reservation_blocker FROM forge_agent.agent_branch_state WHERE owner_id = $1 AND project_alias = ANY($2) ORDER BY project_alias ASC, agent_profile ASC",
        &[&owner, &projects],
    ).map_err(work_err)
}

/// Whether the identity catalog (M44) exists yet
/// (WorkStore._identity_catalog_ready).
pub(crate) fn identity_ready(tx: &mut crate::tx::Tx<'_, '_>) -> Result<bool, WorkError> {
    let rows = tx
        .query_rows(
            "SELECT to_regprocedure('forge_agent.coding_identity_register(text,text,text,text,jsonb,text)') IS NOT NULL AS ready",
            &[],
        )
        .map_err(work_err)?;
    Ok(rows
        .first()
        .and_then(|row| row.try_get("ready").ok())
        .unwrap_or(false))
}

/// Registers one identity and returns the wire identity object
/// (WorkStore._register_identity).
pub(crate) fn register_identity(
    tx: &mut crate::tx::Tx<'_, '_>,
    owner: &str,
    project_alias: &str,
    kind: &str,
    subject: &str,
    document: &Value,
    legacy_digest: &str,
) -> Result<Option<Value>, WorkError> {
    let params: &[&(dyn ToSql + Sync)] = &[
        &owner,
        &project_alias,
        &kind,
        &subject,
        document,
        &legacy_digest,
    ];
    let rows = tx
        .query_rows(
            "SELECT identity_id, generation FROM forge_agent.coding_identity_register($1,$2,$3,$4,$5,$6)",
            params,
        )
        .map_err(work_err)?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let identity_id: Uuid = row
        .try_get("identity_id")
        .map_err(|e| WorkError::store(e.to_string()))?;
    let generation: i32 = row
        .try_get("generation")
        .map_err(|e| WorkError::store(e.to_string()))?;
    Ok(Some(json!({
        "policy_id": identity_id.to_string(),
        "policy_generation": generation,
    })))
}
