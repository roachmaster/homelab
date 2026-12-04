//! Binds repair evidence reads, temporary recipe pins, and review writes.

use crate::io_client::DatabaseRow;
use crate::tx::Tx;
use crate::work_common::{col, work_err};
use forge_work::WorkError;
use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

pub(crate) struct RepairDao<'a> {
    owner: &'a str,
    project: &'a str,
    task: Uuid,
}

pub(crate) struct TaskPin {
    pub profile: String,
    pub recipe: Value,
    pub digest: String,
}

pub(crate) struct SourceReview<'a> {
    pub attempt: Uuid,
    pub plan_decision: Option<Uuid>,
    pub reconciliation_receipt: Uuid,
    pub base_revision: &'a str,
    pub workspace: &'a str,
    pub result_sha: &'a str,
    pub source_revision: i64,
    pub candidate: &'a str,
    pub note: &'a str,
    pub findings: &'a Value,
    pub authorization: &'a Value,
    pub target_publication: Option<Uuid>,
    pub source_publication: Option<Uuid>,
    pub root_task: Uuid,
}

impl<'a> RepairDao<'a> {
    pub(crate) fn new(owner: &'a str, project: &'a str, task: Uuid) -> Self {
        Self {
            owner,
            project,
            task,
        }
    }

    pub(crate) fn candidate_review(
        &self,
        tx: &mut Tx<'_, '_>,
        candidate: &str,
    ) -> Result<Option<DatabaseRow>, WorkError> {
        first_row(
            tx,
            "SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND candidate_commit=$4 ORDER BY review_no DESC LIMIT 1 FOR UPDATE",
            &[&self.owner, &self.project, &self.task, &candidate],
        )
    }

    pub(crate) fn original_pin(&self, tx: &mut Tx<'_, '_>) -> Result<TaskPin, WorkError> {
        let pin = first_row(
            tx,
            "SELECT agent_profile, pinned_recipe, recipe_digest FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3",
            &[&self.owner, &self.project, &self.task],
        )?
        .ok_or_else(|| WorkError::not_found("task"))?;
        Ok(TaskPin {
            profile: col(&pin, "agent_profile")?,
            recipe: col(&pin, "pinned_recipe")?,
            digest: col(&pin, "recipe_digest")?,
        })
    }

    pub(crate) fn set_pin(
        &self,
        tx: &mut Tx<'_, '_>,
        profile: &str,
        recipe: &Value,
        digest: &str,
    ) -> Result<(), WorkError> {
        tx.execute_count(
            "UPDATE forge_agent.coding_tasks SET agent_profile=$1, pinned_recipe=$2, recipe_digest=$3 WHERE owner_id=$4 AND project_alias=$5 AND id=$6",
            &[&profile, recipe, &digest, &self.owner, &self.project, &self.task],
        )
        .map_err(work_err)?;
        Ok(())
    }

    pub(crate) fn make_feedback(
        &self,
        tx: &mut Tx<'_, '_>,
        review: Uuid,
        note: &str,
        findings: &Value,
    ) -> Result<Uuid, WorkError> {
        first_row(
            tx,
            "SELECT forge_agent.coding_make_feedback($1,$2,'repair',$3,$4)::text AS feedback_id",
            &[&review, &self.task, &note, findings],
        )?
        .and_then(|row| {
            row.try_get::<_, Option<String>>("feedback_id")
                .ok()
                .flatten()
        })
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| WorkError::store("make_feedback returned no id"))
    }

    pub(crate) fn schedule_repair(
        &self,
        tx: &mut Tx<'_, '_>,
        review: Uuid,
        feedback: Uuid,
    ) -> Result<String, WorkError> {
        first_row(
            tx,
            "SELECT forge_agent.coding_schedule_repair($1,$2)::text AS repair_task_id",
            &[&review, &feedback],
        )?
        .and_then(|row| {
            row.try_get::<_, Option<String>>("repair_task_id")
                .ok()
                .flatten()
        })
        .ok_or_else(|| WorkError::store("schedule_repair returned no id"))
    }

    pub(crate) fn has_pending_source_review(&self, tx: &mut Tx<'_, '_>) -> Result<bool, WorkError> {
        Ok(first_row(
            tx,
            "SELECT 1 FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND phase='source' AND status IN ('pending','checking')",
            &[&self.owner, &self.project, &self.task],
        )?.is_some())
    }

    pub(crate) fn source_attempt(
        &self,
        tx: &mut Tx<'_, '_>,
        attempt: Uuid,
    ) -> Result<Option<DatabaseRow>, WorkError> {
        first_row(
            tx,
            "SELECT * FROM forge_agent.coding_attempts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4",
            &[&self.owner, &self.project, &self.task, &attempt],
        )
    }

    pub(crate) fn reconciliation_receipt(
        &self,
        tx: &mut Tx<'_, '_>,
        attempt: Uuid,
    ) -> Result<Option<DatabaseRow>, WorkError> {
        first_row(
            tx,
            "SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4 ORDER BY created_at DESC LIMIT 1",
            &[&self.owner, &self.project, &self.task, &attempt],
        )
    }

    pub(crate) fn latest_publication(
        &self,
        tx: &mut Tx<'_, '_>,
    ) -> Result<Option<DatabaseRow>, WorkError> {
        first_row(
            tx,
            "SELECT * FROM forge_agent.coding_publications WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 ORDER BY created_at DESC LIMIT 1",
            &[&self.owner, &self.project, &self.task],
        )
    }

    pub(crate) fn insert_source_review(
        &self,
        tx: &mut Tx<'_, '_>,
        review: SourceReview<'_>,
    ) -> Result<Uuid, WorkError> {
        let row = first_row(
            tx,
            "INSERT INTO forge_agent.coding_reviews(owner_id,project_alias,task_id,attempt_id,plan_decision_id,reconciliation_receipt_id, base_revision,workspace_digest,parent_result_sha256,source_revision,review_no,phase,candidate_commit,summary,findings,owner_decision,target_publication_id,source_publication_id,round) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10, (SELECT coalesce(max(review_no),0)+1 FROM forge_agent.coding_reviews WHERE owner_id=$11 AND project_alias=$12 AND task_id=$13), 'source',$14,$15,$16,$17,$18,$19,coalesce((SELECT repair_rounds FROM forge_agent.coding_review_budget WHERE owner_id=$20 AND project_alias=$21 AND root_task_id=$22),0)) RETURNING review_id",
            &[
                &self.owner,
                &self.project,
                &self.task,
                &review.attempt,
                &review.plan_decision,
                &review.reconciliation_receipt,
                &review.base_revision,
                &review.workspace,
                &review.result_sha,
                &review.source_revision,
                &self.owner,
                &self.project,
                &self.task,
                &review.candidate,
                &review.note,
                review.findings,
                review.authorization,
                &review.target_publication,
                &review.source_publication,
                &self.owner,
                &self.project,
                &review.root_task,
            ],
        )?
        .ok_or_else(|| WorkError::store("source review insert returned no row"))?;
        col(&row, "review_id")
    }

    pub(crate) fn lock_publication(
        &self,
        tx: &mut Tx<'_, '_>,
        publication: Uuid,
    ) -> Result<Option<DatabaseRow>, WorkError> {
        first_row(
            tx,
            "SELECT * FROM forge_agent.coding_publications WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND publication_id=$4 FOR UPDATE",
            &[&self.owner, &self.project, &self.task, &publication],
        )
    }

    pub(crate) fn publication_review(
        &self,
        tx: &mut Tx<'_, '_>,
        review: Uuid,
    ) -> Result<DatabaseRow, WorkError> {
        first_row(
            tx,
            "SELECT * FROM forge_agent.coding_reviews WHERE review_id=$1",
            &[&review],
        )?
        .ok_or_else(|| WorkError::store("publication review missing"))
    }
}

fn first_row(
    tx: &mut Tx<'_, '_>,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<Option<DatabaseRow>, WorkError> {
    Ok(tx
        .query_rows(sql, params)
        .map_err(work_err)?
        .into_iter()
        .next())
}
