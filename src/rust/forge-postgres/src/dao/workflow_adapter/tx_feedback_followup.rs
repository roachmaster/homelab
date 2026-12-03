//! Feedback, owner decisions, and follow-up statement preparation.

use serde_json::Value;
use uuid::Uuid;

use forge_work::work_error::WorkError;

use crate::work_common::work_err;

use super::handle::WorkflowTxImpl;
use super::sql_binding::{refs, Params};

pub(super) struct ControlReceiptParams<'a> {
    pub project: &'a str,
    pub task_id: Uuid,
    pub action: &'a str,
    pub idempotency_key: &'a str,
    pub intent_digest: &'a str,
    pub base_revision: i64,
    pub result_revision: i64,
    pub receipt: &'a Value,
}

impl<'x, 't, 'c, 'o> WorkflowTxImpl<'x, 't, 'c, 'o> {
    pub(super) fn tx_feedback_followup_other_actions_busy(
        &mut self,
        workflow_id: Uuid,
        action_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![Box::new(workflow_id), Box::new(action_id)];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND action_id<>$2 AND status IN ('pending','leased')) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_feedback_followup_feedback_packet(
        &mut self,
        feedback_id: Uuid,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(feedback_id),
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_feedback WHERE feedback_id=$1 AND owner_id=$2 AND project_alias=$3 AND task_id=$4) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_feedback_review(
        &mut self,
        project: &str,
        task_id: Uuid,
        review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(review_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND review_id=$4) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_recovery_busy(
        &mut self,
        workflow_id: Uuid,
        task_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(task_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
            Box::new(workflow_id),
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (a.owner_id, a.project_alias, a.task_id) WHERE t.workflow_id=$1 AND (a.reservation_active OR a.lease_expires_at IS NOT NULL)) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$2 AND (status IN ('queued','running','cancel_requested') OR (id<>$3 AND status IN ('failed','needs_reconcile','quota_blocked','blocked_auth','blocked_permission','cancelled')))) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$4 AND status IN ('pending','leased')) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (p.owner_id, p.project_alias, p.task_id) WHERE t.workflow_id=$5 AND p.status IN ('pending','checking','publishing')) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (q.owner_id, q.project_alias, q.task_id) WHERE t.workflow_id=$6 AND q.status IN ('pending','checking')) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_feedback_followup_recovery_budget(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<Value, WorkError> {
        let params: Params = vec![Box::new(workflow_id)];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT count(*) AS used, coalesce(max(created_at) <= clock_timestamp() - interval '60 seconds', true) AS ready FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind='decide' AND (source_key LIKE 'feedback-delivery-retry:%' OR source_key LIKE 'peer-feedback-delivery-retry:%')) t",
            &params,
        )
        .map(|row| row.unwrap_or(Value::Null))
    }
    pub(super) fn tx_feedback_followup_recovery_attempt_ready(
        &mut self,
        finished_at: &str,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![Box::new(finished_at.to_string())];
        self.tx
            .call_bool(
                "SELECT ($1::timestamptz <= clock_timestamp() - interval '60 seconds') AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_feedback_followup_feedback_resume_used(
        &mut self,
        workflow_id: Uuid,
        feedback_id: &str,
    ) -> Result<i64, WorkError> {
        let params: Params = vec![Box::new(workflow_id), Box::new(feedback_id.to_string())];
        let row = self.one(
            "SELECT to_jsonb(t) FROM (SELECT count(*) AS used FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind='decide' AND status='completed' AND (source_key LIKE 'feedback-delivery-retry:%' OR source_key LIKE 'peer-feedback-delivery-retry:%') AND intent->>'feedback_id'=$2) t",
            &params,
        )?;
        Ok(row
            .map(|doc| doc["used"].as_i64().unwrap_or(0))
            .unwrap_or(0))
    }
    pub(super) fn tx_feedback_followup_needs_reconcile_witness(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_id: &str,
        finished_at: &str,
    ) -> Result<Option<Uuid>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_id.to_string()),
            Box::new(finished_at.to_string()),
        ];
        let rows = self
            .tx
            .query_rows(
                "SELECT event_id FROM forge_agent.coding_events WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND event_kind='needs_reconcile' AND payload->>'attempt_id'=$4 AND created_at >= $5::timestamptz ORDER BY sequence DESC LIMIT 1",
                &refs(&params),
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_feedback_followup_previous_attempt_id(
        &mut self,
        project: &str,
        task_id: Uuid,
        attempt_no: i64,
    ) -> Result<Option<Uuid>, WorkError> {
        let Ok(attempt_no) = i32::try_from(attempt_no) else {
            return Ok(None);
        };
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
            Box::new(attempt_no),
        ];
        let rows = self
            .tx
            .query_rows(
                "SELECT attempt_id FROM forge_agent.coding_attempts WHERE (owner_id, project_alias, task_id, attempt_no) = ($1, $2, $3, $4)",
                &refs(&params),
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_feedback_followup_author_feedback_proof(
        &mut self,
        attempt_id: Uuid,
        kind: &str,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(attempt_id), Box::new(kind.to_string())];
        self.tx
            .call_json(
                "SELECT forge_agent.coding_workflow_author_feedback($1, $2) AS proof",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_feedback_followup_owner_source_history(
        &mut self,
        workflow_id: Uuid,
        source_key: &str,
        source_pattern: &str,
        policies: &[String],
        limit: i64,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(source_key.to_string()),
            Box::new(source_pattern.to_string()),
            Box::new(policies.to_vec()),
            Box::new(limit),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND owner_id=$2 AND kind='decide' AND (source_key=$3 OR source_key LIKE $4 OR intent->>'policy' = ANY($5)) ORDER BY created_at, action_id LIMIT $6) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_owner_followup_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        source_pattern: &str,
        policy: &str,
        task_id: &str,
        idempotency_key: &str,
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(workflow_id),
            Box::new(source_pattern.to_string()),
            Box::new(policy.to_string()),
            Box::new(task_id.to_string()),
            Box::new(idempotency_key.to_string()),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 AND kind='decide' AND (source_key LIKE $4 OR intent->>'policy'=$5) AND intent->'request'->>'task_id'=$6 AND intent->'request'->>'idempotency_key'=$7 LIMIT 2) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_owner_followup_orphaned(
        &mut self,
        workflow_id: Uuid,
        source_pattern: &str,
        policy: &str,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(source_pattern.to_string()),
            Box::new(policy.to_string()),
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND owner_id=$2 AND kind='decide' AND (source_key LIKE $3 OR intent->>'policy'=$4)) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_feedback_followup_owner_workflow_busy(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<bool, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
        ];
        self.tx
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_tasks WHERE workflow_id=$1 AND owner_id=$2 AND status IN ('queued','running','cancel_requested')) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_attempts a JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (a.owner_id, a.project_alias, a.task_id) WHERE t.workflow_id=$3 AND t.owner_id=$4 AND (a.reservation_active OR a.lease_expires_at IS NOT NULL)) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$5 AND owner_id=$6 AND status IN ('pending','leased')) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_publications p JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (p.owner_id, p.project_alias, p.task_id) WHERE t.workflow_id=$7 AND t.owner_id=$8 AND p.status IN ('pending','checking','publishing')) \
                OR EXISTS(SELECT 1 FROM forge_agent.coding_reviews q JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (q.owner_id, q.project_alias, q.task_id) WHERE t.workflow_id=$9 AND t.owner_id=$10 AND q.status IN ('pending','checking')) AS x",
                &refs(&params),
            )
            .map_err(work_err)
    }
    pub(super) fn tx_feedback_followup_deadline_retry_count(
        &mut self,
        workflow_id: Uuid,
    ) -> Result<i64, WorkError> {
        let params: Params = vec![Box::new(workflow_id), Box::new(self.owner.to_string())];
        let row = self.one(
            "SELECT to_jsonb(t) FROM (SELECT count(*) AS n FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND owner_id=$2 AND kind='decide' AND status='completed' AND source_key LIKE 'native-deadline-retry:%') t",
            &params,
        )?;
        Ok(row.map(|doc| doc["n"].as_i64().unwrap_or(0)).unwrap_or(0))
    }
    pub(super) fn tx_feedback_followup_verification_retries_sum(
        &mut self,
        workflow_id: Uuid,
        review_id: Uuid,
    ) -> Result<i64, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(self.owner.to_string()),
            Box::new(review_id),
        ];
        let row = self.one(
            "SELECT to_jsonb(t) FROM (SELECT coalesce(sum(greatest(q.infrastructure_retries - previous.infrastructure_retries, 0)), 0)::integer AS n FROM forge_agent.coding_reviews q JOIN forge_agent.coding_reviews previous ON previous.review_id = q.previous_review_id JOIN forge_agent.coding_tasks t ON (t.owner_id, t.project_alias, t.id) = (q.owner_id, q.project_alias, q.task_id) WHERE t.workflow_id=$1 AND t.owner_id=$2 AND q.review_id <> $3) t",
            &params,
        )?;
        Ok(row.map(|doc| doc["n"].as_i64().unwrap_or(0)).unwrap_or(0))
    }
    pub(super) fn tx_feedback_followup_receipt_review_actions(
        &mut self,
        project: &str,
        workflow_id: Uuid,
        review_id: &str,
        policies: &[String],
    ) -> Result<Vec<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(workflow_id),
            Box::new(review_id.to_string()),
            Box::new(policies.to_vec()),
        ];
        self.many(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 AND kind='decide' AND finish_receipt->'receipt'->>'review_id'=$4 AND intent->>'policy' = ANY($5)) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_latest_review(
        &mut self,
        project: &str,
        task_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 ORDER BY review_no DESC LIMIT 1) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_peer_for_source_review(
        &mut self,
        workflow_id: Uuid,
        source_task_id: Uuid,
        source_review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![
            Box::new(workflow_id),
            Box::new(source_task_id),
            Box::new(source_review_id),
        ];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_reviews WHERE workflow_id=$1 AND source_task_id=$2 AND source_review_id=$3 AND target_kind='code' AND status='decided' ORDER BY created_at DESC LIMIT 1 FOR UPDATE) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_decided_action_for_review(
        &mut self,
        workflow_id: Uuid,
        workflow_review_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(workflow_id), Box::new(workflow_review_id)];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND workflow_review_id=$2 AND kind='decide' AND status='completed') t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_critic_attempt_binding(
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
            "SELECT to_jsonb(t) FROM (SELECT pinned_recipe, recipe_digest, workflow_id, workflow_review_id, review_target_sha256 FROM forge_agent.coding_attempts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_owner_capability(
        &mut self,
    ) -> Result<Option<Value>, WorkError> {
        let available = self.tx.call_bool(
            "SELECT to_regprocedure('forge_agent.owner_continuation_capability()') IS NOT NULL AS x",
            &[],
        ).map_err(work_err)?;
        if !available {
            return Ok(None);
        }
        let allowed = self.tx.call_bool(
            "SELECT has_function_privilege(current_user, 'forge_agent.owner_continuation_capability()', 'EXECUTE') AS x",
            &[],
        ).map_err(work_err)?;
        if !allowed {
            return Ok(None);
        }
        self.tx
            .call_json(
                "SELECT forge_agent.owner_continuation_capability() AS capability",
                &[],
            )
            .map_err(work_err)
    }
    pub(super) fn tx_feedback_followup_insert_control_receipt(
        &mut self,
        receipt_params: ControlReceiptParams<'_>,
    ) -> Result<(), WorkError> {
        let params: Params = vec![
            Box::new(self.owner.to_string()),
            Box::new(receipt_params.project.to_string()),
            Box::new(receipt_params.task_id),
            Box::new(receipt_params.action.to_string()),
            Box::new(receipt_params.idempotency_key.to_string()),
            Box::new(receipt_params.intent_digest.to_string()),
            Box::new(receipt_params.base_revision),
            Box::new(receipt_params.result_revision),
            Box::new(receipt_params.receipt.clone()),
        ];
        self.exec(
            "INSERT INTO forge_agent.coding_control_receipts (owner_id, project_alias, task_id, action, idempotency_key, intent_digest, base_revision, result_revision, receipt_json) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9::jsonb)",
            &params,
        )
        .map(|_| ())
    }
    pub(super) fn tx_feedback_followup_owner_queue_task(
        &mut self,
        project: &str,
        task_id: Uuid,
        workspace_digest: &str,
        feedback_id: Uuid,
        feedback_sha256: &str,
        note: &str,
    ) -> Result<Option<i64>, WorkError> {
        let params: Params = vec![
            Box::new(workspace_digest.to_string()),
            Box::new(feedback_id),
            Box::new(feedback_sha256.to_string()),
            Box::new(note.to_string()),
            Box::new(self.owner.to_string()),
            Box::new(project.to_string()),
            Box::new(task_id),
        ];
        let rows = self
            .tx
            .query_rows(
                "UPDATE forge_agent.coding_tasks SET status='queued', revision=revision+1, resume_workspace_digest=$1, feedback_id=$2, feedback_sha256=$3, legacy_resume_note=$4, auto_repair=false, workflow_feedback_review_id=NULL, workflow_feedback_sha256=NULL, updated_at=clock_timestamp() WHERE owner_id=$5 AND project_alias=$6 AND id=$7 RETURNING revision",
                &refs(&params),
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<i64>>(0)))
    }
    pub(super) fn tx_feedback_followup_make_feedback(
        &mut self,
        review_id: Uuid,
        task_id: Uuid,
        summary: &str,
        findings: &Value,
    ) -> Result<Option<Uuid>, WorkError> {
        let params: Params = vec![
            Box::new(review_id),
            Box::new(task_id),
            Box::new(summary.to_string()),
            Box::new(findings.clone()),
        ];
        let rows = self
            .tx
            .query_rows(
                "SELECT forge_agent.coding_make_feedback($1, $2, 'repair', $3, $4::jsonb) AS id",
                &refs(&params),
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.get::<usize, Option<Uuid>>(0)))
    }
    pub(super) fn tx_feedback_followup_feedback_by_id(
        &mut self,
        feedback_id: Uuid,
    ) -> Result<Option<Value>, WorkError> {
        let params: Params = vec![Box::new(feedback_id)];
        self.one(
            "SELECT to_jsonb(t) FROM (SELECT feedback_sha256, feedback_json FROM forge_agent.coding_feedback WHERE feedback_id=$1) t",
            &params,
        )
    }
    pub(super) fn tx_feedback_followup_clear_pending_review(
        &mut self,
        review_id: Uuid,
        previous_review_id: Uuid,
    ) -> Result<u64, WorkError> {
        let params: Params = vec![Box::new(review_id), Box::new(previous_review_id)];
        let count = self
            .tx
            .execute_count(
                "UPDATE forge_agent.coding_reviews SET candidate_commit=NULL, gate_manifest_sha256=NULL, verification='{}'::jsonb, owner_decision=NULL WHERE review_id=$1 AND status='pending' AND previous_review_id=$2",
                &refs(&params),
            )
            .map_err(work_err)?;
        Ok(count)
    }
}
