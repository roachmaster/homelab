//! Scoped native attempt, output chunk, and reconciliation evidence queries.

use forge_work::work_error::WorkError;
use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use super::scope::ExternalTxImpl;
use super::sql::{refs, Params};
use crate::work_common::work_err;

impl ExternalTxImpl<'_, '_, '_, '_> {
    pub(super) fn read_native_attempt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        revision: i64,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(revision),
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
        ];
        self.one(
            "SELECT to_jsonb(s) FROM (SELECT a.*,r.receipt_id FROM forge_agent.coding_attempts a JOIN forge_agent.coding_reconciliation_receipts r ON(r.owner_id,r.project_alias,r.task_id,r.attempt_id,r.task_revision)=(a.owner_id,a.project_alias,a.task_id,a.attempt_id,$1) WHERE(a.owner_id,a.project_alias,a.task_id,a.attempt_id)=($2,$3,$4,$5) AND a.phase='stopped' AND NOT a.reservation_active AND a.lease_expires_at IS NULL AND a.outcome='awaiting_review' AND a.published_at IS NOT NULL ORDER BY r.created_at DESC LIMIT 1) s",
            &params,
        )
    }

    pub(super) fn read_result_chunks(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<String>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
        ];
        let rows = self
            .tx
            .query_rows(
                "SELECT content FROM forge_agent.coding_result_chunks WHERE(owner_id,project_alias,task_id,attempt_id)=($1,$2,$3,$4) ORDER BY chunk_index",
                &refs(&params),
            )
            .map_err(work_err)?;
        Ok(rows.iter().map(|row| row.get::<usize, String>(0)).collect())
    }

    pub(super) fn read_failed_attempt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        revision: i64,
        outcome: &str,
        summary: &str,
    ) -> Result<Option<Value>, WorkError> {
        // The plan path's query selects a.summary; the code
        // path's does not (its summary is a filter literal in
        // both). The outcome distinguishes them: 'failed'
        // carries the summary column, 'needs_reconcile' does
        // not - matching the two Python SELECT lists.
        let select_summary = if outcome == "failed" {
            "a.summary,"
        } else {
            ""
        };
        let sql = format!(
            "SELECT to_jsonb(s) FROM (SELECT a.attempt_id,{select_summary}a.unit_name,r.receipt_id,r.stop_proof FROM forge_agent.coding_attempts a JOIN forge_agent.coding_reconciliation_receipts r ON(r.owner_id,r.project_alias,r.task_id,r.attempt_id,r.task_revision)=(a.owner_id,a.project_alias,a.task_id,a.attempt_id,$1) WHERE(a.owner_id,a.project_alias,a.task_id,a.attempt_id)=($2,$3,$4,$5) AND a.phase='stopped' AND NOT a.reservation_active AND a.lease_expires_at IS NULL AND a.published_at IS NOT NULL AND a.outcome=$6 AND a.result_sha256 IS NULL AND a.result_byte_count IS NULL AND a.result_chunk_count IS NULL AND NOT EXISTS(SELECT FROM forge_agent.coding_result_chunks c WHERE c.attempt_id=a.attempt_id) AND a.summary=$7 ORDER BY r.created_at DESC LIMIT 1) s"
        );
        let params: Params = vec![
            Box::new(revision),
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
            Box::new(outcome.to_string()),
            Box::new(summary.to_string()),
        ];
        self.one(&sql, &params)
    }

    pub(super) fn read_reconciliation_by(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        receipt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
            Box::new(receipt_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE(owner_id,project_alias,task_id,attempt_id,receipt_id)=($1,$2,$3,$4,$5)) t",
            &params,
        )
    }

    pub(super) fn read_attempt_unit_name(
        &mut self,
        attempt_id: Uuid,
    ) -> Result<Option<String>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&attempt_id];
        self.tx
            .call_scalar(
                "SELECT unit_name FROM forge_agent.coding_attempts WHERE attempt_id=$1",
                params,
            )
            .map_err(work_err)
    }
}
