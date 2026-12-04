//! Scoped workflow and review writes.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use forge_work::work_error::WorkError;
use forge_work::workflow_tx::BusyCheck;

use crate::work_common::work_err;

use super::handle::WorkflowTxImpl;
use super::sql_binding::{refs, uuid_of, Params};

impl<'x, 't, 'c, 'o> WorkflowTxImpl<'x, 't, 'c, 'o> {
    // -- row writes ------------------------------------------------

    pub(super) fn tx_mutations_insert_task(&mut self, row: &Value) -> Result<(), WorkError> {
        self.insert_row("coding_tasks", row, "").map(|_| ())
    }
    pub(super) fn tx_mutations_queue_workflow_review(
        &mut self,
        row: &Value,
    ) -> Result<Option<Uuid>, WorkError> {
        let (sql, params) = self.insert_sql("coding_workflow_reviews", row)?;
        let sql = format!("{sql} ON CONFLICT DO NOTHING RETURNING workflow_review_id");
        let rows = self.tx.query_rows(&sql, &refs(&params)).map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_mutations_insert_action(&mut self, row: &Value) -> Result<Uuid, WorkError> {
        let (sql, params) = self.insert_sql("coding_workflow_actions", row)?;
        let sql = format!("{sql} RETURNING action_id");
        let rows = self.tx.query_rows(&sql, &refs(&params)).map_err(work_err)?;
        rows.first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0))
            .ok_or_else(|| WorkError::store("insert_action returned no action_id"))
    }
    pub(super) fn tx_mutations_insert_action_if_absent(
        &mut self,
        row: &Value,
    ) -> Result<(), WorkError> {
        self.insert_row("coding_workflow_actions", row, "ON CONFLICT DO NOTHING")
            .map(|_| ())
    }
    pub(super) fn tx_mutations_update_workflow(
        &mut self,
        workflow_id: Uuid,
        set: &Value,
    ) -> Result<u64, WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        self.update_row("coding_workflows", "workflow_id=$1", params, set)
    }
    pub(super) fn tx_mutations_update_task(
        &mut self,
        task_id: Uuid,
        set: &Value,
    ) -> Result<u64, WorkError> {
        let params: Params = vec![Box::new(self.owner.to_string()), Box::new(task_id)];
        self.update_row("coding_tasks", "owner_id=$1 AND id=$2", params, set)
    }
    pub(super) fn tx_mutations_update_workflow_review(
        &mut self,
        review_id: Uuid,
        set: &Value,
    ) -> Result<u64, WorkError> {
        let params: Params = vec![Box::new(review_id)];
        self.update_row(
            "coding_workflow_reviews",
            "workflow_review_id=$1",
            params,
            set,
        )
    }
    pub(super) fn tx_mutations_update_action(
        &mut self,
        action_id: Uuid,
        set: &Value,
    ) -> Result<u64, WorkError> {
        let params: Params = vec![Box::new(action_id)];
        self.update_row("coding_workflow_actions", "action_id=$1", params, set)
    }
    pub(super) fn tx_mutations_update_review_row(
        &mut self,
        review_id: Uuid,
        set: &Value,
    ) -> Result<u64, WorkError> {
        let params: Params = vec![Box::new(review_id)];
        self.update_row("coding_reviews", "review_id=$1", params, set)
    }
    pub(super) fn tx_mutations_set_workflow_phase(
        &mut self,
        workflow_id: Uuid,
        phase: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&phase, &workflow_id, &phase];
        let rows = self
            .tx
            .query_rows(
                "UPDATE forge_agent.coding_workflows SET phase=$1,updated_at=clock_timestamp() WHERE workflow_id=$2 AND enabled AND phase NOT IN('completed','cancelled','escalated') AND phase IS DISTINCT FROM $3 RETURNING root_task_id",
                params,
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_mutations_cancel_workflow_tasks(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        let affected = self.many(
            "SELECT to_jsonb(t) FROM (SELECT id,project_alias,status,revision FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND status NOT IN('completed','cancelled','cancel_requested') FOR UPDATE) t",
            &params,
        )?;
        self.exec(
            "UPDATE forge_agent.coding_tasks SET cancelled_at=CASE WHEN status='running' THEN NULL ELSE clock_timestamp() END,status=CASE WHEN status='running' THEN 'cancel_requested' ELSE 'cancelled' END,revision=revision+1,updated_at=clock_timestamp() WHERE workflow_id=$1 AND status NOT IN('completed','cancelled','cancel_requested')",
            &params,
        )?;
        Ok(affected)
    }
    pub(super) fn tx_mutations_escalate_workflow_tasks(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        let affected = self.many(
            "SELECT to_jsonb(t) FROM (SELECT id,project_alias,status,revision FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND status IN('queued','running') FOR UPDATE) t",
            &params,
        )?;
        self.exec(
            "UPDATE forge_agent.coding_tasks SET cancelled_at=CASE WHEN status='queued' THEN clock_timestamp() ELSE NULL END,status=CASE WHEN status='queued' THEN 'cancelled' ELSE 'cancel_requested' END,revision=revision+1,updated_at=clock_timestamp() WHERE workflow_id=$1 AND status IN('queued','running')",
            &params,
        )?;
        Ok(affected)
    }
    pub(super) fn tx_mutations_cancel_pending_actions(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<(), WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        self.exec(
            "UPDATE forge_agent.coding_workflow_actions SET status='cancelled',lease_token=NULL,lease_expires_at=NULL,updated_at=clock_timestamp() WHERE workflow_id=$1 AND status IN('pending','leased')",
            &params,
        )
        .map(|_| ())
    }
    pub(super) fn tx_mutations_handoff_pending_actions(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<(), WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        self.exec(
            "UPDATE forge_agent.coding_workflow_actions SET status='handoff',lease_token=NULL,lease_expires_at=NULL,updated_at=clock_timestamp() WHERE workflow_id=$1 AND status IN('pending','leased')",
            &params,
        )
        .map(|_| ())
    }
    // -- claim + recover -------------------------------------------

    pub(super) fn tx_mutations_claim_action(
        &mut self,
        worker_id: &str,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(self.owner.to_string())];
        let candidate = self.one(
            "SELECT to_jsonb(t) FROM (SELECT a.* FROM forge_agent.coding_workflow_actions a JOIN forge_agent.coding_workflows w ON w.workflow_id=a.workflow_id WHERE a.owner_id=$1 AND a.kind IN('review','decide') AND w.enabled AND w.phase NOT IN('completed','cancelled','escalated') AND(a.status='pending' OR(a.status='leased' AND a.lease_expires_at<=clock_timestamp())) ORDER BY a.created_at FOR UPDATE OF a SKIP LOCKED LIMIT 1) t",
            &params,
        )?;
        let Some(candidate) = candidate else {
            return Ok(None);
        };
        let action_id = uuid_of(&candidate["action_id"]);
        let params: Params = vec![Box::new(worker_id.to_string()), Box::new(action_id)];
        self.one(
            "WITH u AS (UPDATE forge_agent.coding_workflow_actions SET status='leased',worker_id=$1,lease_token=gen_random_uuid(),lease_expires_at=clock_timestamp()+interval '60 seconds',updated_at=clock_timestamp() WHERE action_id=$2 RETURNING *) SELECT to_jsonb(u) FROM u",
            &params,
        )
    }
    pub(super) fn tx_mutations_recover_workflows(&mut self) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(self.owner.to_string())];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflows WHERE owner_id=$1 AND phase NOT IN('completed','cancelled','escalated') ORDER BY created_at) t",
            &params,
        )
    }
    pub(super) fn tx_mutations_recover_tasks(
        &mut self,
        workflow_id: Uuid,
        project: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(workflow_id),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT t.*,a.phase AS attempt_phase,a.result_sha256,a.reservation_active,a.lease_expires_at,a.published_at,a.summary AS attempt_summary,a.outcome AS attempt_outcome FROM forge_agent.coding_tasks t LEFT JOIN forge_agent.coding_attempts a ON(a.owner_id,a.project_alias,a.task_id,a.attempt_id)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id) WHERE t.owner_id=$1 AND t.project_alias=$2 AND t.workflow_id=$3 ORDER BY t.created_at) t",
            &params,
        )
    }
    pub(super) fn tx_mutations_peer_review_state(
        &mut self,
        workflow_review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(workflow_review_id)];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT target_kind,status FROM forge_agent.coding_workflow_reviews WHERE workflow_review_id=$1) t",
            &params,
        )
    }
    pub(super) fn tx_mutations_reconciliation_exists(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &project, &task_id, &attempt_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4) AS ready",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_mutations_latest_publication(
        &mut self,
        review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(review_id)];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT publication_id,status FROM forge_agent.coding_publications WHERE review_id=$1 ORDER BY created_at DESC LIMIT 1) t",
            &params,
        )
    }
    pub(super) fn tx_mutations_merge_action_active(
        &mut self,
        publication_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&publication_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE source_publication_id=$1 AND kind='merge' AND status IN('pending','leased')) AS active",
                params,
            )
            .map_err(work_err)
    }
    pub(super) fn tx_mutations_ensure_decide_action(
        &mut self,
        workflow_review_id: Uuid,
        source_key: &str,
    ) -> Result<(), WorkError> {
        let params: Params = vec![
            Box::new(source_key.to_string()),
            Box::new(workflow_review_id),
        ];
        self.exec(
            "INSERT INTO forge_agent.coding_workflow_actions(workflow_id,owner_id,project_alias,workflow_review_id,kind,source_key) SELECT workflow_id,owner_id,project_alias,workflow_review_id,'decide',$1 FROM forge_agent.coding_workflow_reviews WHERE workflow_review_id=$2 AND status='reviewing' ON CONFLICT DO NOTHING",
            &params,
        )
        .map(|_| ())
    }
    pub(super) fn tx_mutations_hosted_merge_candidates(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT p.*,q.candidate_commit,q.gate_manifest_sha256 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id,t.latest_attempt_id)=(p.owner_id,p.project_alias,p.task_id,p.attempt_id) JOIN forge_agent.coding_reviews q ON q.review_id=p.review_id WHERE t.workflow_id=$1 AND p.status='published' AND q.status='approved' AND q.repair_task_id IS NULL AND q.owner_decision->>'closed_by'='peer_reviewer' AND (SELECT h.required_green FROM forge_agent.coding_hosted_checks h WHERE h.publication_id=p.publication_id AND h.candidate_commit=p.commit_sha ORDER BY h.observed_at DESC,h.observation_id DESC LIMIT 1) IS TRUE ORDER BY p.created_at DESC) t",
            &params,
        )
    }
    pub(super) fn tx_mutations_insert_merge_action(
        &mut self,
        workflow_id: Uuid,
        project: &str,
        publication_id: Uuid,
        commit_sha: &str,
    ) -> Result<(), WorkError> {
        let source_key = format!("{publication_id}:{commit_sha}");
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(source_key),
            Box::new(publication_id),
        ];
        self.exec(
            "INSERT INTO forge_agent.coding_workflow_actions(workflow_id,owner_id,project_alias,kind,source_key,source_publication_id) VALUES($1,$2,$3,'merge',$4,$5) ON CONFLICT DO NOTHING",
            &params,
        )?;
        let params: Params = vec![Box::new(workflow_id)];
        self.exec(
            "UPDATE forge_agent.coding_workflows SET phase='merging',updated_at=clock_timestamp() WHERE workflow_id=$1 AND phase NOT IN('cancelled','escalated','completed')",
            &params,
        )
        .map(|_| ())
    }
    pub(super) fn tx_mutations_workflow_busy(
        &mut self,
        workflow_id: Uuid,
        check: BusyCheck,
    ) -> Result<bool, WorkError> {
        let tasks_broad = "EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND status IN('queued','running','cancel_requested','failed','needs_reconcile','quota_blocked','blocked_auth','blocked_permission','cancelled'))";
        let tasks_narrow = "EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND status IN('queued','running','cancel_requested'))";
        let attempts = "EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(a.owner_id,a.project_alias,a.task_id) WHERE t.workflow_id=$1 AND(a.reservation_active OR a.lease_expires_at IS NOT NULL))";
        let actions = "EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND status IN('pending','leased'))";
        let pubs_any = "EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(p.owner_id,p.project_alias,p.task_id) WHERE t.workflow_id=$1)";
        let pubs_checking = "EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(p.owner_id,p.project_alias,p.task_id) WHERE t.workflow_id=$1 AND p.status IN('pending','checking','publishing'))";
        let reviews = "EXISTS(SELECT 1 FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(q.owner_id,q.project_alias,q.task_id) WHERE t.workflow_id=$1 AND q.status IN('pending','checking'))";
        let workflow_reviews = "EXISTS(SELECT 1 FROM forge_agent.coding_workflow_reviews WHERE workflow_id=$1 AND status IN('pending','reviewing'))";
        let parts: Vec<&str> = match check {
            BusyCheck::PeerSource => vec![tasks_broad, attempts, actions, pubs_any, reviews],
            BusyCheck::Ingress => vec![tasks_narrow, actions, pubs_checking, reviews],
            BusyCheck::ModelRoute => {
                vec![attempts, actions, workflow_reviews, reviews, pubs_checking]
            }
            BusyCheck::Preparation => {
                vec![tasks_broad, attempts, actions, pubs_checking, reviews]
            }
            BusyCheck::QuotaWait => {
                let tasks_wait = "EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND(status IN('queued','running','cancelled','cancel_requested') OR cancelled_at IS NOT NULL))";
                vec![tasks_wait, actions, attempts]
            }
            BusyCheck::NativeCiRecovery => {
                let attempts_live = "EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(a.owner_id,a.project_alias,a.task_id) WHERE t.workflow_id=$1 AND(a.phase<>'stopped' OR a.reservation_active OR a.lease_expires_at IS NOT NULL))";
                vec![tasks_broad, attempts_live, actions, reviews, pubs_checking]
            }
        };
        let sql = format!("SELECT {} AS busy", parts.join(" OR "));
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        self.tx.call_bool(&sql, params).map_err(work_err)
    }
    pub(super) fn tx_mutations_writer_active(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&workflow_id];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(a.owner_id,a.project_alias,a.task_id) WHERE t.workflow_id=$1 AND(a.reservation_active OR a.lease_expires_at IS NOT NULL)) AS writer",
                params,
            )
            .map_err(work_err)
    }
}
