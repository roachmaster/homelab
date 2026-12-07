//! Retry budgets, reconciliation receipts, and recovery evidence.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use forge_work::work_error::WorkError;
use forge_work::workflow_tx::WorkflowTx;

use crate::error::AdapterError;
use crate::tx::Tx;
use crate::work_common::work_err;

use super::handle::WorkflowTxImpl;
use super::sql_binding::{refs, Params};

impl<'x, 't, 'c, 'o> WorkflowTxImpl<'x, 't, 'c, 'o> {
    // -- retry allowance amendment ---------------------------------

    pub(super) fn tx_retry_receipts_amend_policy_available(&mut self) -> Result<bool, WorkError> {
        self.tx
            .call_bool(
                "SELECT to_regprocedure('forge_agent.amend_agent_retry_policy(text,uuid,jsonb)') IS NOT NULL AS available",
                &[],
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_allowance_workflows(
        &mut self,
        position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        let (created_at, workflow_id) = match position {
            Some((created_at, workflow_id)) => (Some(created_at.to_string()), Some(workflow_id)),
            None => (None, None),
        };
        let projects: Vec<String> = self.allowed_projects.to_vec();
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(projects),
            Box::new(created_at.clone()),
            Box::new(created_at),
            Box::new(workflow_id),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT w.* FROM forge_agent.coding_workflows w JOIN forge_agent.coding_review_budget b ON(b.owner_id,b.project_alias,b.root_task_id)=(w.owner_id,w.project_alias,w.root_task_id) WHERE w.owner_id=$1 AND w.project_alias=ANY($2) AND w.phase NOT IN('completed','cancelled') AND ((w.snapshot->>'max_plan_revisions')::integer<20 OR (w.snapshot->>'max_code_revisions')::integer<20 OR b.policy->'max_rounds'<>'20'::jsonb OR b.policy->'max_stagnant_rounds'<>'20'::jsonb OR b.policy->'max_infrastructure_retries'<>'20'::jsonb) AND NOT EXISTS(SELECT FROM forge_agent.coding_events e WHERE(e.owner_id,e.project_alias,e.task_id)=(w.owner_id,w.project_alias,w.root_task_id) AND e.event_kind='checkpoint' AND e.payload->>'stage'='retry_policy_updated' AND e.payload->>'policy'='forge-agent-retry-v1' AND e.payload->>'scope_id'=w.workflow_id::text) AND ($3::timestamptz IS NULL OR (w.created_at,w.workflow_id)>($4::timestamptz,$5::uuid)) ORDER BY w.created_at,w.workflow_id LIMIT 64) t",
            &params,
        )
    }
    pub(super) fn tx_retry_receipts_allowance_manual_tasks(
        &mut self,
        repair_policy: &Value,
        position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        let (created_at, task_id) = match position {
            Some((created_at, task_id)) => (Some(created_at.to_string()), Some(task_id)),
            None => (None, None),
        };
        let projects: Vec<String> = self.allowed_projects.to_vec();
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(projects),
            Box::new(repair_policy.clone()),
            Box::new(repair_policy.clone()),
            Box::new(created_at.clone()),
            Box::new(created_at),
            Box::new(task_id),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT t.project_alias,t.id,t.created_at,t.agent_profile,t.mode,b.policy FROM forge_agent.coding_tasks t JOIN forge_agent.coding_review_budget b ON(b.owner_id,b.project_alias,b.root_task_id)=(t.owner_id,t.project_alias,t.id) WHERE t.owner_id=$1 AND t.project_alias=ANY($2) AND t.workflow_id IS NULL AND (t.status NOT IN('completed','cancelled') OR EXISTS(SELECT FROM forge_agent.coding_tasks child WHERE(child.owner_id,child.project_alias,child.repair_root_task_id)=(t.owner_id,t.project_alias,t.id) AND child.status NOT IN('completed','cancelled'))) AND b.policy IS DISTINCT FROM $3 AND (b.policy-ARRAY['max_rounds','max_stagnant_rounds','max_infrastructure_retries'])=($4::jsonb-ARRAY['max_rounds','max_stagnant_rounds','max_infrastructure_retries']) AND ($5::timestamptz IS NULL OR (t.created_at,t.id)>($6::timestamptz,$7::uuid)) ORDER BY t.created_at,t.id LIMIT 64) t",
            &params,
        )
    }
    pub(super) fn tx_retry_receipts_amend_retry_allowance(
        &mut self,
        project: &str,
        root_task_id: Uuid,
        policy: &Value,
    ) -> Result<(), WorkError> {
        self.savepoint("retry_allowance_scope")?;
        let params: &[&(dyn ToSql + Sync)] = &[&project, &root_task_id, policy];
        let result = self.tx.call_void(
            "SELECT forge_agent.amend_agent_retry_policy($1,$2,$3)",
            params,
        );
        let outcome = match result {
            Ok(()) => Ok(()),
            Err(error) => {
                self.rollback_to_savepoint("retry_allowance_scope")?;
                match &error {
                    AdapterError::Sql { state, .. }
                        if state.as_deref() == Some("P0009")
                            || state.as_deref() == Some("P0006") =>
                    {
                        Ok(())
                    }
                    _ => Err(work_err(error)),
                }
            }
        };
        self.release_savepoint("retry_allowance_scope")?;
        outcome
    }
    pub(super) fn tx_retry_receipts_control_receipt(
        &mut self,
        project: &str,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(idempotency_key.to_string()),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4) t",
            &params,
        )
    }
    pub(super) fn tx_retry_receipts_deadline_witnessed(
        &mut self,
        task_id: Uuid,
        attempt_id: Uuid,
        deadline_at: &str,
    ) -> Result<bool, WorkError> {
        let owner = self.owner.to_string();
        let attempt = attempt_id.to_string();
        let params: &[&(dyn ToSql + Sync)] = &[&owner, &task_id, &attempt, &deadline_at];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_events WHERE owner_id=$1 AND task_id=$2 AND event_kind='needs_reconcile' AND payload->>'attempt_id'=$3 AND payload->>'reason' IN('deadline_exceeded','stopped_without_publication') AND created_at>=$4::timestamptz) AS witnessed",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_blocked_event(
        &mut self,
        task_id: Uuid,
        started_at: &str,
    ) -> Result<bool, WorkError> {
        let owner = self.owner.to_string();
        let params: &[&(dyn ToSql + Sync)] = &[&owner, &task_id, &started_at];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_events WHERE owner_id=$1 AND task_id=$2 AND created_at>=$3::timestamptz AND (event_kind IN('quota_blocked','blocked_auth','blocked_permission','cancel_requested','cancelled') OR payload->>'status' IN('quota_blocked','blocked_auth','blocked_permission','cancel_requested','cancelled'))) AS blocked",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_sibling_failure(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &task_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND id<>$2 AND status IN('failed','needs_reconcile','quota_blocked','blocked_auth','blocked_permission','cancelled')) AS sibling_failure",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_legacy_deadline_actions(
        &mut self,
        workflow_id: Uuid,
        project: &str,
        task_id: Uuid,
        attempt_started_at: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(forge_work::workflow::NATIVE_DEADLINE_POLICY.to_string()),
            Box::new(task_id.to_string()),
            Box::new(task_id),
            Box::new(attempt_started_at.to_string()),
        ];
        let sql = "SELECT to_jsonb(x) FROM (SELECT a.* FROM forge_agent.coding_workflow_actions a WHERE a.workflow_id=$1 \
          AND a.owner_id=$2 AND a.project_alias=$3 AND a.kind='decide' AND a.status='completed' \
          AND a.source_key LIKE 'native-deadline-retry:%' AND a.intent->>'policy'=$4 \
          AND a.intent->>'task_id'=$5 AND NOT EXISTS( \
            SELECT FROM forge_agent.coding_attempts p WHERE(p.owner_id,p.project_alias,p.task_id)=(a.owner_id,a.project_alias,$6) \
            AND p.phase='stopped' AND p.result_sha256 IS NOT NULL AND NOT p.reservation_active AND p.lease_expires_at IS NULL \
            AND p.published_at>a.created_at AND p.published_at<$7::timestamptz \
            AND EXISTS(SELECT FROM forge_agent.coding_reconciliation_receipts r WHERE(r.owner_id,r.project_alias,r.task_id,r.attempt_id)=(p.owner_id,p.project_alias,p.task_id,p.attempt_id))) \
          ORDER BY a.created_at,a.action_id) x";
        self.many(sql, &params)
    }
    pub(super) fn tx_retry_receipts_retained_resume_receipt(
        &mut self,
        task_id: Uuid,
        receipt_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(task_id),
            Box::new(receipt_id),
            Box::new(idempotency_key.to_string()),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT r.attempt_id,r.task_revision,r.workspace_digest,c.receipt_json               FROM forge_agent.coding_reconciliation_receipts r               JOIN forge_agent.coding_control_receipts c ON(c.owner_id,c.project_alias,c.task_id)=(r.owner_id,r.project_alias,r.task_id)               WHERE r.task_id=$2 AND r.receipt_id=$3               AND c.action='resume' AND c.idempotency_key=$4 AND c.base_revision=r.task_revision               AND c.result_revision=r.task_revision+1 AND r.owner_id=$1) t",
            &params,
        )
    }
    pub(super) fn tx_retry_receipts_action_by_source_review(
        &mut self,
        workflow_id: Uuid,
        review_id: Uuid,
        kind: &str,
        source_key: &str,
        for_update: bool,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(review_id),
            Box::new(kind.to_string()),
            Box::new(source_key.to_string()),
        ];
        let lock = if for_update { " FOR UPDATE" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND workflow_review_id=$2 AND kind=$3 AND source_key=$4{lock}) t"
        );
        self.one(&sql, &params)
    }
    pub(super) fn tx_retry_receipts_insert_workflow_review(
        &mut self,
        row: &Value,
    ) -> Result<Uuid, WorkError> {
        let (sql, params) = self.insert_sql("coding_workflow_reviews", row)?;
        let sql = format!("{sql} RETURNING workflow_review_id");
        let rows = self.tx.query_rows(&sql, &refs(&params)).map_err(work_err)?;
        rows.first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0))
            .ok_or_else(|| WorkError::store("insert_workflow_review returned no id"))
    }
    pub(super) fn tx_retry_receipts_insert_readiness_successor(
        &mut self,
        review_id: Uuid,
        receipt_id: Uuid,
        summary: &str,
    ) -> Result<Uuid, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&receipt_id, &summary, &review_id];
        let rows = self
            .tx
            .query_rows(
                "INSERT INTO forge_agent.coding_reviews(owner_id,project_alias,task_id,attempt_id,plan_decision_id,scope_plan_decision_id,reconciliation_receipt_id,               base_revision,workspace_digest,parent_result_sha256,source_revision,review_no,round,stagnant_rounds,infrastructure_retries,previous_review_id,               findings,verified_finding_ids,verification,summary,phase,owner_decision)               SELECT owner_id,project_alias,task_id,attempt_id,plan_decision_id,scope_plan_decision_id,$1,               base_revision,workspace_digest,parent_result_sha256,source_revision,review_no+1,round,stagnant_rounds,infrastructure_retries,review_id,               findings,verified_finding_ids,verification-'failure_stage'-'exception_type',$2,phase,owner_decision               FROM forge_agent.coding_reviews WHERE review_id=$3 RETURNING review_id",
                params,
            )
            .map_err(work_err)?;
        rows.first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0))
            .ok_or_else(|| WorkError::store("insert_readiness_successor returned no id"))
    }
    // -- F4e provider model-route probes ---------------------------

    pub(super) fn tx_retry_receipts_model_route_actions(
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
            "SELECT to_jsonb(t) FROM (SELECT source_key,intent,finish_receipt FROM forge_agent.coding_workflow_actions WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 AND kind='decide' AND status='completed' AND source_key LIKE 'provider-model-route:%' ORDER BY created_at,action_id LIMIT 2) t",
            &params,
        )
    }
    pub(super) fn tx_retry_receipts_newer_plan_task_exists(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        task_id: Uuid,
        created_at: &str,
        or_equal: bool,
    ) -> Result<bool, WorkError> {
        let comparison = if or_equal { ">=" } else { ">" };
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 AND mode IN('plan','implement') AND id<>$4 AND created_at{comparison}$5::timestamptz) AS newer"
        );
        let created = created_at.to_string();
        let params: &[&(dyn ToSql + Sync)] =
            &[&self.owner, &project, &workflow_id, &task_id, &created];
        self.tx.call_bool(&sql, params).map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_workflow_task_blocked(
        &mut self,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &workflow_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 AND (cancelled_at IS NOT NULL OR status IN('cancelled','cancel_requested','queued','running'))) AS blocked",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_operator_cancel_event_exists(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id) WHERE t.workflow_id=$1 AND e.event_kind IN('cancelled','cancel_requested') AND e.payload->'actor'->>'kind'='operator') AS by_operator",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_successful_route_attempt(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        profile: &str,
        model: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] =
            &[&self.owner, &project, &workflow_id, &profile, &model];
        let rows = self
            .tx
            .query_rows(
                "SELECT a.attempt_id FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(a.owner_id,a.project_alias,a.task_id) WHERE t.owner_id=$1 AND t.project_alias=$2 AND t.workflow_id=$3 AND a.agent_profile=$4 AND a.pinned_recipe->>'model'=$5 AND a.outcome='awaiting_review' AND a.published_at IS NOT NULL ORDER BY a.finished_at DESC,a.attempt_id DESC LIMIT 1",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_retry_receipts_quota_resume_used(
        &mut self,
        workflow_id: Uuid,
        episode: &str,
    ) -> Result<i64, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &episode];
        let rows = self
            .tx
            .query_rows(
                "SELECT count(*) FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind='decide' AND status='completed' AND source_key LIKE 'provider-quota-resume:%' AND intent->>'episode_id'=$2",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<i64>>(0))
            .unwrap_or(0))
    }
    pub(super) fn tx_retry_receipts_workflow_review_open(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_reviews WHERE workflow_id=$1 AND status IN('pending','reviewing')) AS open",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_plan_resume_exists(
        &mut self,
        project: &str,
        root_task_id: Uuid,
        plan_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &root_task_id, &plan_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_plan_decisions WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND decision_id=$4 AND decision='resume') AS resumed",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_retry_receipts_readiness_for_worker(
        &mut self,
        worker_id: &str,
        incarnation: Uuid,
        policy_digest: &str,
        activated_at: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let activated = activated_at.to_string();
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(worker_id.to_string()),
            Box::new(incarnation),
            Box::new(policy_digest.to_string()),
            Box::new(activated),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT policy_digest,projects,profiles FROM forge_agent.coding_worker_readiness WHERE owner_id=$1 AND worker_id=$2 AND incarnation=$3 AND policy_digest=$4 AND observed_at>=clock_timestamp()-interval '90 seconds' AND observed_at>=$5::timestamptz) t",
            &params,
        )
    }
    pub(super) fn tx_retry_receipts_binary_pin_busy(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        task_id: Uuid,
        created_at: &str,
    ) -> Result<bool, WorkError> {
        let created = created_at.to_string();
        let params: &[&(dyn ToSql + Sync)] = &[
            &workflow_id,
            &task_id,
            &created,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &workflow_id,
            &self.owner,
            &project,
            &task_id,
            &workflow_id,
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND id<>$2 AND mode IN('plan','implement') AND created_at>=$3::timestamptz) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$4 AND(status IN('queued','running','cancelled','cancel_requested') OR cancelled_at IS NOT NULL)) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(a.owner_id,a.project_alias,a.task_id) WHERE t.workflow_id=$5 AND(a.reservation_active OR a.lease_expires_at IS NOT NULL)) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$6 AND status IN('pending','leased')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_reviews WHERE workflow_id=$7 AND status IN('pending','reviewing')) \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_plan_decisions WHERE owner_id=$8 AND project_alias=$9 AND task_id=$10 AND decision='resume') \
                 OR EXISTS(SELECT 1 FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id) WHERE t.workflow_id=$11 AND e.event_kind IN('cancelled','cancel_requested')) AS busy",
                params,
            )
            .map_err(work_err)
    }
    // -- F4f continuation probes -------------------------------

    pub(super) fn tx_retry_receipts_workflow_root(
        &mut self,
        project: &str,
        workflow_id: Uuid,
    ) -> Result<Option<Uuid>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id, &self.owner, &project];
        let rows = self
            .tx
            .query_rows(
                "SELECT root_task_id FROM forge_agent.coding_workflows WHERE workflow_id=$1 AND owner_id=$2 AND project_alias=$3",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_retry_receipts_task_workflow(
        &mut self,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<Uuid>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &task_id];
        let rows = self
            .tx
            .query_rows(
                "SELECT workflow_id FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_retry_receipts_continuation_source(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        root_task_id: Uuid,
    ) -> Result<Value, WorkError> {
        let agg = |inner: &str| {
            format!("SELECT coalesce(jsonb_agg(to_jsonb(s)),'[]'::jsonb) AS value FROM ({inner}) s")
        };
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        let read = |tx: &mut Tx, sql: &str, params: &[&(dyn ToSql + Sync)]| {
            tx.call_json(sql, params)
                .map_err(work_err)
                .map(|value| value.unwrap_or_else(|| serde_json::json!([])))
        };
        let tasks = read(
            self.tx,
            &agg("SELECT t.* FROM forge_agent.coding_tasks t WHERE workflow_id=$1 ORDER BY id"),
            params,
        )?;
        let attempts = read(
            self.tx,
            &agg("SELECT a.* FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(a.owner_id,a.project_alias,a.task_id) WHERE t.workflow_id=$1 ORDER BY a.attempt_id"),
            params,
        )?;
        let stops = read(
            self.tx,
            &agg("SELECT r.* FROM forge_agent.coding_reconciliation_receipts r JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(r.owner_id,r.project_alias,r.task_id) WHERE t.workflow_id=$1 ORDER BY r.receipt_id"),
            params,
        )?;
        let events = read(
            self.tx,
            &agg("SELECT e.* FROM forge_agent.coding_events e JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(e.owner_id,e.project_alias,e.task_id) WHERE t.workflow_id=$1 ORDER BY e.task_id,e.sequence"),
            params,
        )?;
        let controls = read(
            self.tx,
            &agg("SELECT c.* FROM forge_agent.coding_control_receipts c JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(c.owner_id,c.project_alias,c.task_id) WHERE t.workflow_id=$1 ORDER BY c.task_id,c.idempotency_key"),
            params,
        )?;
        let budget_params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &root_task_id];
        let budget = self
            .tx
            .call_json(
                "SELECT to_jsonb(b) AS value FROM forge_agent.coding_review_budget b WHERE owner_id=$1 AND project_alias=$2 AND root_task_id=$3",
                budget_params,
            )
            .map_err(work_err)?;
        Ok(serde_json::json!({
            "tasks": tasks,
            "attempts": attempts,
            "stops": stops,
            "events": events,
            "controls": controls,
            "repair_budget": budget.unwrap_or(Value::Null),
        }))
    }
}
