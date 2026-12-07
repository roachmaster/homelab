//! Binds scope, replay lookups, admission writes, and identity records for a submission.

use crate::tx::Tx;
use crate::work_common::{col, work_err};
use forge_work::work_requests::{DeliveryAdmission, SubmitRequest};
use forge_work::WorkError;
use serde_json::Value;
use uuid::Uuid;

pub(crate) struct SubmissionDao<'a> {
    owner: &'a str,
    request: &'a SubmitRequest,
}

pub(crate) struct QueuedTask<'a> {
    pub id: Uuid,
    pub title: &'a str,
    pub intent: &'a str,
    pub recipe: &'a Value,
    pub auto_repair: bool,
    pub review_required: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum DefectReference {
    Task,
    NativeWorkflow,
    ExternalWorkflow,
}

impl<'a> SubmissionDao<'a> {
    pub(crate) fn new(owner: &'a str, request: &'a SubmitRequest) -> Self {
        Self { owner, request }
    }

    pub(crate) fn recorded_receipt(
        &self,
        tx: &mut Tx<'_, '_>,
    ) -> Result<Option<crate::io_client::DatabaseRow>, WorkError> {
        let rows = tx
            .query_rows(
                "SELECT t.intent_digest, e.payload AS receipt_json FROM forge_agent.coding_tasks t JOIN forge_agent.coding_events e ON (e.owner_id, e.project_alias, e.task_id) = (t.owner_id, t.project_alias, t.id) AND e.sequence = 1 WHERE t.owner_id = $1 AND t.project_alias = $2 AND t.idempotency_key = $3",
                &[&self.owner, &self.request.project_alias, &self.request.idempotency_key],
            )
            .map_err(work_err)?;
        Ok(rows.into_iter().next())
    }

    pub(crate) fn frozen_policy(
        &self,
        tx: &mut Tx<'_, '_>,
    ) -> Result<Option<(String, Option<Uuid>)>, WorkError> {
        tx.query_rows(
            "SELECT w.policy_digest,i.workflow_policy_id FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w ON w.workflow_id=t.workflow_id LEFT JOIN forge_agent.coding_task_identities i ON (i.owner_id,i.project_alias,i.task_id)=(t.owner_id,t.project_alias,t.id) WHERE t.owner_id=$1 AND t.project_alias=$2 AND t.idempotency_key=$3",
            &[&self.owner, &self.request.project_alias, &self.request.idempotency_key],
        )
        .map_err(work_err)?
        .first()
        .map(|row| Ok((col(row, "policy_digest")?, col(row, "workflow_policy_id")?)))
        .transpose()
    }

    pub(crate) fn pending_count(&self, tx: &mut Tx<'_, '_>) -> Result<i64, WorkError> {
        let rows = tx
            .query_rows(
                "SELECT count(*) AS pending FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND status IN ('queued','running','cancel_requested')",
                &[&self.owner, &self.request.project_alias],
            )
            .map_err(work_err)?;
        col(
            rows.first()
                .ok_or_else(|| WorkError::store("pending count missing"))?,
            "pending",
        )
    }

    pub(crate) fn admit_delivery_repair(
        &self,
        tx: &mut Tx<'_, '_>,
        authority: &DeliveryAdmission,
        intent: &str,
    ) -> Result<bool, WorkError> {
        let rows = tx
            .query_rows(
                "SELECT forge_agent.delivery_repair_admit($1,$2,$3,$4)",
                &[
                    &authority.operation_id,
                    &authority.generation,
                    &authority.lease_token,
                    &intent,
                ],
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.try_get(0).ok())
            .unwrap_or(false))
    }

    pub(crate) fn delivery_head(&self, tx: &mut Tx<'_, '_>) -> Result<Option<String>, WorkError> {
        Ok(tx
            .call_json(
                "SELECT forge_agent.delivery_project_head($1)",
                &[&self.request.project_alias],
            )
            .map_err(work_err)?
            .and_then(|value| value["commit_sha"].as_str().map(str::to_string)))
    }

    pub(crate) fn merged_workflow_head(
        &self,
        tx: &mut Tx<'_, '_>,
    ) -> Result<Option<String>, WorkError> {
        let rows = tx
            .query_rows(
                "SELECT a.finish_receipt->'receipt'->>'merge_commit' AS head FROM forge_agent.coding_workflow_actions a JOIN forge_agent.coding_workflows w USING (workflow_id) WHERE a.owner_id = $1 AND a.project_alias = $2 AND a.kind = 'merge' AND a.status = 'completed' AND a.finish_receipt->>'status' = 'merged' AND a.finish_receipt->'receipt'->>'merge_commit' = a.intent->>'merge_commit' AND w.phase = 'completed' ORDER BY a.updated_at DESC, a.action_id DESC LIMIT 1",
                &[&self.owner, &self.request.project_alias],
            )
            .map_err(work_err)?;
        match rows.first() {
            Some(row) => col(row, "head"),
            None => Ok(None),
        }
    }

    pub(crate) fn defect_reference_exists(
        &self,
        tx: &mut Tx<'_, '_>,
        reference: DefectReference,
        id: Uuid,
    ) -> Result<bool, WorkError> {
        let sql = match reference {
            DefectReference::Task => "SELECT 1 AS found FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR SHARE",
            DefectReference::NativeWorkflow => "SELECT 1 AS found FROM forge_agent.coding_workflows WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 FOR SHARE",
            DefectReference::ExternalWorkflow => "SELECT 1 FROM forge_external_workflow.workflows WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 FOR SHARE",
        };
        let rows = tx
            .query_rows(sql, &[&self.owner, &self.request.project_alias, &id])
            .map_err(work_err)?;
        Ok(!rows.is_empty())
    }

    pub(crate) fn insert_task(
        &self,
        tx: &mut Tx<'_, '_>,
        task: QueuedTask<'_>,
    ) -> Result<(), WorkError> {
        tx.execute_count(
            "INSERT INTO forge_agent.coding_tasks (owner_id, project_alias, id, idempotency_key, intent_digest, base_revision, mode, agent_profile, title, prompt, acceptance_criteria, pinned_recipe, recipe_digest, status, revision, auto_repair, review_required) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'queued',1,$14,$15)",
            &[
                &self.owner,
                &self.request.project_alias,
                &task.id,
                &self.request.idempotency_key,
                &task.intent,
                &self.request.base_revision,
                &self.request.mode,
                &self.request.agent_profile,
                &task.title,
                &self.request.prompt,
                &self.request.acceptance_criteria,
                task.recipe,
                &self.request.recipe_digest,
                &task.auto_repair,
                &task.review_required,
            ],
        )
        .map_err(work_err)?;
        Ok(())
    }

    pub(crate) fn save_defect(
        &self,
        tx: &mut Tx<'_, '_>,
        task_id: Uuid,
        defect: &Option<Value>,
    ) -> Result<(), WorkError> {
        tx.execute_count(
            "UPDATE forge_agent.coding_tasks SET task_kind=$1, defect=$2 WHERE owner_id=$3 AND project_alias=$4 AND id=$5",
            &[&self.request.task_kind, defect, &self.owner, &self.request.project_alias, &task_id],
        )
        .map_err(work_err)?;
        Ok(())
    }

    pub(crate) fn insert_workflow(
        &self,
        tx: &mut Tx<'_, '_>,
        task_id: Uuid,
        digest: &str,
        snapshot: &Value,
    ) -> Result<Uuid, WorkError> {
        let rows = tx
            .query_rows(
                "INSERT INTO forge_agent.coding_workflows(owner_id,project_alias,root_task_id,policy_digest,snapshot) VALUES($1,$2,$3,$4,$5) RETURNING workflow_id",
                &[&self.owner, &self.request.project_alias, &task_id, &digest, snapshot],
            )
            .map_err(work_err)?;
        let id = col(
            rows.first()
                .ok_or_else(|| WorkError::store("workflow insert returned no row"))?,
            "workflow_id",
        )?;
        tx.execute_count(
            "UPDATE forge_agent.coding_tasks SET workflow_required=true, workflow_id=$1 WHERE owner_id=$2 AND project_alias=$3 AND id=$4",
            &[&id, &self.owner, &self.request.project_alias, &task_id],
        )
        .map_err(work_err)?;
        Ok(id)
    }

    pub(crate) fn identity_ready(&self, tx: &mut Tx<'_, '_>) -> Result<bool, WorkError> {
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

    pub(crate) fn register_identity(
        &self,
        tx: &mut Tx<'_, '_>,
        kind: &str,
        subject: &str,
        document: &Value,
        legacy_digest: &str,
    ) -> Result<Uuid, WorkError> {
        let rows = tx
            .query_rows(
                "SELECT identity_id, generation FROM forge_agent.coding_identity_register($1,$2,$3,$4,$5,$6)",
                &[&self.owner, &self.request.project_alias, &kind, &subject, document, &legacy_digest],
            )
            .map_err(work_err)?;
        col(
            rows.first()
                .ok_or_else(|| WorkError::store("identity register returned no row"))?,
            "identity_id",
        )
    }

    pub(crate) fn save_identities(
        &self,
        tx: &mut Tx<'_, '_>,
        task: Uuid,
        recipe: Uuid,
        workflow: Option<Uuid>,
        policy: Option<Uuid>,
    ) -> Result<(), WorkError> {
        tx.execute_count(
            "INSERT INTO forge_agent.coding_task_identities(owner_id,project_alias,task_id,recipe_id,workflow_id,workflow_policy_id) VALUES($1,$2,$3,$4,$5,$6)",
            &[&self.owner, &self.request.project_alias, &task, &recipe, &workflow, &policy],
        )
        .map_err(work_err)?;
        Ok(())
    }

    pub(crate) fn bind_delivery_repair(
        &self,
        tx: &mut Tx<'_, '_>,
        authority: &DeliveryAdmission,
        task_id: Uuid,
        receipt: &Value,
    ) -> Result<bool, WorkError> {
        let rows = tx
            .query_rows(
                "SELECT forge_agent.delivery_repair_bind($1,$2,$3,$4,$5)",
                &[
                    &authority.operation_id,
                    &authority.generation,
                    &authority.lease_token,
                    &task_id,
                    receipt,
                ],
            )
            .map_err(work_err)?;
        Ok(rows
            .first()
            .and_then(|row| row.try_get(0).ok())
            .unwrap_or(false))
    }
}
