//! Plan decisions, review provenance, and lineage reads.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use forge_work::plan_lineage::{M52_SOURCE_SHA256, PREFIX as PLAN_LINEAGE_PREFIX};
use forge_work::work_error::WorkError;

use crate::work_common::work_err;

use super::handle::WorkflowTxImpl;
use super::sql_binding::{refs, Params};

impl<'x, 't, 'c, 'o> WorkflowTxImpl<'x, 't, 'c, 'o> {
    pub(super) fn tx_plan_lineage_delivery_head(
        &mut self,
        project: &str,
    ) -> Result<Option<String>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&project];
        let head = self
            .tx
            .call_json(
                "SELECT forge_agent.delivery_project_head($1) AS head",
                params,
            )
            .map_err(work_err)?;
        Ok(head.and_then(|value| {
            value
                .get("commit_sha")
                .and_then(Value::as_str)
                .map(str::to_string)
        }))
    }
    pub(super) fn tx_plan_lineage_continuation_receipt_action(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        kind: Option<&str>,
    ) -> Result<Option<Uuid>, WorkError> {
        let task = task_id.to_string();
        let (sql, params): (&str, Params) = match kind {
            Some(kind) => (
                "SELECT action_id FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind=$2 AND status='completed' AND source_key LIKE 'policy-continuation:%' AND finish_receipt->'receipt'->>'task_id'=$3",
                vec![
                    Box::new(workflow_id) as Box<dyn ToSql + Sync + Send>,
                    Box::new(kind.to_string()) as Box<dyn ToSql + Sync + Send>,
                    Box::new(task) as Box<dyn ToSql + Sync + Send>,
                ],
            ),
            None => (
                "SELECT action_id FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND status='completed' AND source_key LIKE 'policy-continuation:%' AND finish_receipt->'receipt'->>'task_id'=$2",
                vec![
                    Box::new(workflow_id) as Box<dyn ToSql + Sync + Send>,
                    Box::new(task) as Box<dyn ToSql + Sync + Send>,
                ],
            ),
        };
        let rows = self.tx.query_rows(sql, &refs(&params)).map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_plan_lineage_startup_action_intent(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(workflow_id), Box::new(task_id.to_string())];
        let row = self.one(
            "SELECT to_jsonb(t) FROM (SELECT intent FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind='decide' AND status='completed' AND source_key LIKE 'unstarted-plan-resume:%' AND finish_receipt->'receipt'->>'task_id'=$2) t",
            &params,
        )?;
        Ok(row.map(|row| row["intent"].clone()))
    }
    pub(super) fn tx_plan_lineage_reviews_of_attempt(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(task_id), Box::new(attempt_id)];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reviews WHERE task_id=$1 AND attempt_id=$2 FOR UPDATE) t",
            &params,
        )
    }
    pub(super) fn tx_plan_lineage_result_chunk_count(
        &mut self,
        attempt_id: Uuid,
    ) -> Result<i64, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&attempt_id];
        let rows = self
            .tx
            .query_rows(
                "SELECT count(*) FROM forge_agent.coding_result_chunks WHERE attempt_id=$1",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<i64>>(0))
            .unwrap_or(0))
    }
    pub(super) fn tx_plan_lineage_workflow_review_decided_plan(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(task_id),
            Box::new(attempt_id),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_reviews WHERE workflow_id=$1 AND target_kind='plan' AND source_task_id=$2 AND source_attempt_id=$3 AND status='decided') t",
            &params,
        )
    }
    pub(super) fn tx_plan_lineage_plan_receipt_digest(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
    ) -> Result<Option<String>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&task_id, &attempt_id, &task_revision];
        self.tx
            .call_text(
                "SELECT workspace_digest FROM forge_agent.coding_reconciliation_receipts WHERE task_id=$1 AND attempt_id=$2 AND task_revision=$3",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_materialization_markers(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let attempt = attempt_id.to_string();
        let params: Params = vec![Box::new(task_id), Box::new(attempt)];
        let rows = self.many(
            "SELECT to_jsonb(t) FROM (SELECT payload FROM forge_agent.coding_events WHERE task_id=$1 AND event_kind='checkpoint' AND payload->>'stage'='unstarted_plan_workspace_materialized' AND payload->>'attempt_id'=$2) t",
            &params,
        )?;
        Ok(rows.iter().map(|row| row["payload"].clone()).collect())
    }
    pub(super) fn tx_plan_lineage_plan_direction_busy(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND status IN('queued','running','cancel_requested')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$2 AND status IN('pending','leased')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t USING(owner_id,project_alias) WHERE t.id=p.task_id AND t.workflow_id=$3) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON t.id=q.task_id WHERE t.workflow_id=$4 AND q.status IN('pending','checking')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_control_receipts c JOIN forge_agent.coding_tasks t ON t.id=c.task_id WHERE t.workflow_id=$5 AND c.action='cancel') \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON t.id=e.task_id WHERE t.workflow_id=$6 AND e.event_kind IN('cancelled','cancel_requested') AND(e.payload->>'cause'='operator_request' OR e.payload->'actor'->>'kind'='operator')) AS busy",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_plan_source_present(&mut self) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&M52_SOURCE_SHA256];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM pg_proc WHERE pronamespace=(SELECT oid FROM pg_namespace WHERE nspname='forge_coding_worker_api') AND proname='read_plan' AND proargtypes='2950 2950'::oidvector AND encode(sha256(convert_to(prosrc,'UTF8')),'hex')=$1) AS present",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_plan_lineage_busy(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<bool, WorkError> {
        let like = format!("{PLAN_LINEAGE_PREFIX}%");
        let params: &[&(dyn ToSql + Sync)] = &[
            &attempt_id,
            &task_id,
            &attempt_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &like,
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_result_chunks WHERE attempt_id=$1) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_reviews WHERE task_id=$2 AND attempt_id=$3) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$4 AND status IN('pending','leased')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON t.id=a.task_id WHERE t.workflow_id=$5 AND(a.reservation_active OR a.lease_expires_at IS NOT NULL)) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$6 AND status IN('queued','running','cancel_requested')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON t.id=p.task_id WHERE t.workflow_id=$7 AND p.status IN('pending','checking','publishing')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$8 AND source_key LIKE $9) AS busy",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_cancel_receipt_exists(
        &mut self,
        project: &str,
        task_ids: &[Uuid],
    ) -> Result<bool, WorkError> {
        let ids: Vec<Uuid> = task_ids.to_vec();
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &ids];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=ANY($3::uuid[]) AND action='cancel') AS cancelled",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_verified_local_reviews(
        &mut self,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<Vec<Uuid>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &self.owner, &project];
        let rows = self
            .tx
            .query_rows(
                "SELECT q.review_id FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(q.owner_id,q.project_alias,q.task_id) WHERE t.workflow_id=$1 AND q.owner_id=$2 AND q.project_alias=$3 AND q.phase='local' AND q.verification->'checks_passed'='true'::jsonb AND q.verification->'cleanup_confirmed'='true'::jsonb ORDER BY q.created_at DESC LIMIT 64",
                params,
            )
            .map_err(work_err)?;
        Ok(rows.iter().map(|row| row.get::<usize, Uuid>(0)).collect())
    }
    pub(super) fn tx_plan_lineage_postfix_event_state(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        event_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &workflow_id, &event_id];
        let rows = self
            .tx
            .query_rows(
                "SELECT to_jsonb(t) AS doc FROM (SELECT e.used, e.attempt_limit AS \"limit\", e.status, (SELECT count(*) FROM forge_agent.coding_retry_event_admissions a WHERE a.event_id=e.event_id) AS admissions FROM forge_agent.coding_retry_events e WHERE e.owner_id=$1 AND e.project_alias=$2 AND e.scope_kind='native_workflow' AND e.scope_id=$3 AND e.kind='infrastructure' AND e.phase_id='infrastructure' AND e.event_id=$4) t",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Value>>(0)))
    }
    pub(super) fn tx_plan_lineage_unstarted_busy(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[
            &attempt_id,
            &task_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_result_chunks WHERE attempt_id=$1) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_events WHERE task_id=$2 AND event_kind='checkpoint' AND payload->>'stage' IS DISTINCT FROM 'unstarted_plan_workspace_materialized') \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$3 AND status IN('queued','running','cancel_requested')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$4 AND status IN('pending','leased')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_control_receipts c JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(c.owner_id,c.project_alias,c.task_id) WHERE t.workflow_id=$5 AND c.action='cancel') \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id) WHERE t.workflow_id=$6 AND e.event_kind IN('cancelled','cancel_requested') AND(e.payload->>'cause'='operator_request' OR e.payload->'actor'->>'kind'='operator')) AS busy",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_continuation_busy(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &workflow_id, &workflow_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND status IN('pending','leased')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(q.owner_id,q.project_alias,q.task_id) WHERE t.workflow_id=$2 AND q.status IN('pending','checking','retry_infrastructure')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(p.owner_id,p.project_alias,p.task_id) WHERE t.workflow_id=$3) AS busy",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_insert_action_returning(
        &mut self,
        row: &Value,
    ) -> Result<Option<Uuid>, WorkError> {
        let (sql, params) = self.insert_sql("coding_workflow_actions", row)?;
        let sql = format!("{sql} ON CONFLICT DO NOTHING RETURNING action_id");
        let rows = self.tx.query_rows(&sql, &refs(&params)).map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_plan_lineage_handoff_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(workflow_id),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT source_key,intent,finish_receipt FROM forge_agent.coding_workflow_actions WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 AND kind='decide' AND status='completed' AND source_key LIKE 'provider-author-handoff:%' ORDER BY created_at,action_id LIMIT 2) t",
            &params,
        )
    }
    pub(super) fn tx_plan_lineage_quota_source_attempt(
        &mut self,
        project: &str,
        profile: &str,
        model: &str,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(profile.to_string()),
            Box::new(model.to_string()),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT a.* FROM forge_agent.coding_attempts a \
              WHERE a.owner_id=$1 AND a.project_alias=$2 AND a.agent_profile=$3 \
              AND a.pinned_recipe->>'backend'='antigravity' AND a.pinned_recipe->>'model'=$4 \
              AND a.outcome='quota_blocked' AND a.phase='stopped' \
              AND a.published_at IS NOT NULL AND a.finished_at IS NOT NULL \
              AND NOT a.reservation_active AND a.lease_expires_at IS NULL \
              AND EXISTS (SELECT FROM forge_agent.coding_reconciliation_receipts stopped \
                WHERE (stopped.owner_id, stopped.project_alias, stopped.task_id, stopped.attempt_id) = \
                      (a.owner_id, a.project_alias, a.task_id, a.attempt_id) \
                  AND stopped.stop_proof->>'scope_stopped'='true' \
                  AND stopped.stop_proof->>'source'='systemd' \
                  AND stopped.stop_proof->>'unit_name'=a.unit_name) \
              AND NOT EXISTS (SELECT FROM forge_agent.coding_attempts succeeded \
                WHERE succeeded.owner_id=a.owner_id AND succeeded.project_alias=a.project_alias \
                  AND succeeded.agent_profile=a.agent_profile \
                  AND succeeded.pinned_recipe->>'model'=a.pinned_recipe->>'model' \
                  AND succeeded.outcome='awaiting_review' AND succeeded.published_at IS NOT NULL \
                  AND succeeded.finished_at>a.finished_at) \
              ORDER BY a.finished_at DESC, a.attempt_id DESC LIMIT 1) t",
            &params,
        )
    }
    pub(super) fn tx_plan_lineage_handoff_busy(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(task_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND \
                  (cancelled_at IS NOT NULL OR status IN ('running','cancelled','cancel_requested') \
                   OR id<>$2 AND status='queued')) \
                OR EXISTS(SELECT FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t \
                  ON (t.owner_id, t.project_alias, t.id) = (a.owner_id, a.project_alias, a.task_id) \
                  WHERE t.workflow_id=$3 AND (a.reservation_active OR a.lease_expires_at IS NOT NULL)) \
                OR EXISTS(SELECT FROM forge_agent.coding_workflow_actions WHERE workflow_id=$4 AND status IN ('pending','leased')) \
                OR EXISTS(SELECT FROM forge_agent.coding_workflow_reviews WHERE workflow_id=$5 AND status IN ('pending','reviewing')) \
                OR EXISTS(SELECT FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t \
                  ON (t.owner_id, t.project_alias, t.id) = (q.owner_id, q.project_alias, q.task_id) \
                  WHERE t.workflow_id=$6 AND q.status IN ('pending','checking')) \
                OR EXISTS(SELECT FROM forge_agent.coding_publications q JOIN forge_agent.coding_tasks t \
                  ON (t.owner_id, t.project_alias, t.id) = (q.owner_id, q.project_alias, q.task_id) \
                  WHERE t.workflow_id=$7 AND q.status IN ('pending','checking','publishing')) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_latest_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE (owner_id, project_alias, task_id, attempt_id) = ($1, $2, $3, $4) ORDER BY created_at DESC, receipt_id DESC LIMIT 1) t",
            &params,
        )
    }
    pub(super) fn tx_plan_lineage_correction_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
        task_revision: i64,
        receipt_id: Option<Uuid>,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id),
            Box::new(task_revision),
            Box::new(receipt_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4 AND task_revision=$5 AND ($6::uuid IS NULL OR receipt_id=$6) ORDER BY created_at DESC LIMIT 1) t",
            &params,
        )
    }
    pub(super) fn tx_plan_lineage_any_live_attempt(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (a.owner_id, a.project_alias, a.task_id) WHERE t.workflow_id=$1 AND (a.reservation_active OR a.lease_expires_at IS NOT NULL)) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_correction_busy(
        &mut self,
        workflow_id: Uuid,
        action_id: Option<Uuid>,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(action_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND status IN ('queued','running','cancel_requested')) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$2 AND status IN ('pending','leased') AND action_id IS DISTINCT FROM $3::uuid) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (p.owner_id, p.project_alias, p.task_id) WHERE t.workflow_id=$4 AND p.status IN ('pending','checking','publishing')) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (q.owner_id, q.project_alias, q.task_id) WHERE t.workflow_id=$5 AND q.status IN ('pending','checking')) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_correction_replay_actions(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(task_id.to_string()),
            Box::new(idempotency_key.to_string()),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND source_key LIKE 'peer-reviewer-correction:%' AND intent->'request'->>'task_id'=$2 AND intent->'request'->>'idempotency_key'=$3 LIMIT 2) t",
            &params,
        )
    }
    pub(super) fn tx_plan_lineage_superseding_available(&mut self) -> Result<bool, WorkError> {
        self.tx
            .call_bool(
                "SELECT (count(*) = 2 AND to_regclass('forge_agent.coding_workflow_reviews_one_live_source') IS NOT NULL) AS x FROM pg_attribute WHERE attrelid = to_regclass('forge_agent.coding_workflow_reviews') AND NOT attisdropped AND ((attname='review_generation' AND atttypid='integer'::regtype AND attnotnull) OR (attname='supersedes_review_id' AND atttypid='uuid'::regtype))",
                &[],
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_superseding_busy(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (a.owner_id, a.project_alias, a.task_id) WHERE t.workflow_id=$1 AND (a.phase<>'stopped' OR a.reservation_active OR a.lease_expires_at IS NOT NULL)) \
                OR EXISTS(SELECT FROM forge_agent.coding_tasks WHERE workflow_id=$2 AND status IN ('queued','running','cancel_requested','failed','needs_reconcile','quota_blocked','blocked_auth','blocked_permission','cancelled')) \
                OR EXISTS(SELECT FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (p.owner_id, p.project_alias, p.task_id) WHERE t.workflow_id=$3) \
                OR EXISTS(SELECT FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (q.owner_id, q.project_alias, q.task_id) WHERE t.workflow_id=$4 AND q.status IN ('pending','checking')) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_plan_lineage_deciding_action(
        &mut self,
        workflow_id: Uuid,
        review_id: Uuid,
        source_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(review_id),
            Box::new(source_key.to_string()),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND workflow_review_id=$2 AND kind='decide' AND source_key=$3 FOR UPDATE) t",
            &params,
        )
    }
}
