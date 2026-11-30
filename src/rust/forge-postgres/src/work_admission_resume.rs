use serde_json::Value;
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use crate::work_common::{advisory_lock, col, notify, run_tx, work_err, MAX_REVISION};
use crate::work_control::ControlTask;
use crate::work_control_policy::publication_busy;
use crate::work_rows::{insert_event, outcome_for, pinned_recipe_for};
use crate::work_store::PgWorkStore;

/// The statuses Python's resume refuses outright (NON_RESUMABLE).
const NON_RESUMABLE: [&str; 4] = ["queued", "running", "cancel_requested", "completed"];

struct ResumeControlReceipt {
    action: String,
    intent_digest: String,
    receipt_json: Value,
}

struct ResumeReviewRow {
    review_id: Uuid,
    attempt_id: Uuid,
    status: String,
    reason: Option<String>,
    candidate_commit: Option<String>,
}

struct ResumeReconciliationReceipt {
    attempt_id: Uuid,
    task_revision: i64,
    workspace_digest: String,
}

struct AttemptReservation {
    reserved: i64,
    attempt_stopped: Option<bool>,
}

struct ResumeTaskUpdate<'a> {
    project_alias: &'a str,
    task_id: Uuid,
    expected_revision: i64,
    agent_profile: &'a str,
    recipe_document: &'a Value,
    recipe_digest: &'a str,
    workspace_digest: &'a str,
    note: &'a str,
    review_required: bool,
}

trait ResumePort {
    fn owner(&self) -> &str;
    fn max_pending(&self) -> i64;
    fn tx_scope_id(&self) -> u64;
    fn lock_project(&mut self, project_alias: &str) -> Result<(), forge_work::WorkError>;
    fn load_task_for_update(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
    ) -> Result<Option<ControlTask>, forge_work::WorkError>;
    fn control_receipt(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Option<ResumeControlReceipt>, forge_work::WorkError>;
    fn outcome_for(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        receipt_revision: i64,
        replayed: bool,
    ) -> Result<forge_work::ControlOutcome, forge_work::WorkError>;
    fn any_publication_exists(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
    ) -> Result<bool, forge_work::WorkError>;
    fn publication_busy(&mut self, task: &ControlTask) -> Result<bool, forge_work::WorkError>;
    fn reviews_for_attempt(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<ResumeReviewRow>, forge_work::WorkError>;
    fn reconciliation_receipt(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        receipt_id: Uuid,
    ) -> Result<Option<ResumeReconciliationReceipt>, forge_work::WorkError>;
    fn attempt_reservation(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Option<Uuid>,
    ) -> Result<AttemptReservation, forge_work::WorkError>;
    fn pending_count(&mut self, project_alias: &str) -> Result<i64, forge_work::WorkError>;
    fn pinned_recipe(
        &mut self,
        project_alias: &str,
        recipe_digest: &str,
    ) -> Result<Option<Value>, forge_work::WorkError>;
    fn update_task_resumed(
        &mut self,
        update: &ResumeTaskUpdate<'_>,
    ) -> Result<Option<i64>, forge_work::WorkError>;
    fn insert_resumed_event(
        &mut self,
        request: &forge_work::work_requests::ResumeRequest,
        payload: Value,
    ) -> Result<(), forge_work::WorkError>;
    fn insert_resume_receipt(
        &mut self,
        request: &forge_work::work_requests::ResumeRequest,
        intent: &str,
        new_revision: i64,
        receipt: &Value,
    ) -> Result<(), forge_work::WorkError>;
    fn notify(&mut self) -> Result<(), forge_work::WorkError>;
}

struct PgResumePort<'a, 'b, 'c> {
    tx: &'a mut crate::tx::Tx<'b, 'c>,
    store: &'a PgWorkStore,
}

impl ResumePort for PgResumePort<'_, '_, '_> {
    fn owner(&self) -> &str {
        &self.store.owner
    }

    fn max_pending(&self) -> i64 {
        self.store.max_pending
    }

    fn tx_scope_id(&self) -> u64 {
        self.tx.scope_id()
    }

    fn lock_project(&mut self, project_alias: &str) -> Result<(), forge_work::WorkError> {
        advisory_lock(self.tx, &self.store.owner, project_alias)
    }

    fn load_task_for_update(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
    ) -> Result<Option<ControlTask>, forge_work::WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&self.store.owner, &project_alias, &task_id];
        let rows = self
            .tx
            .query_rows(
                "SELECT id, correlation_id, project_alias, base_revision, mode, status, revision, latest_attempt_id, plan_decision_id, review_required, workflow_required, workflow_id, workflow_review_id FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE",
                params,
            )
            .map_err(work_err)?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let task = ControlTask {
            task_id,
            project_alias: project_alias.to_string(),
            status: col(row, "status")?,
            mode: col(row, "mode")?,
            plan_decision_id: col(row, "plan_decision_id")?,
            revision: col(row, "revision")?,
            latest_attempt_id: col(row, "latest_attempt_id")?,
            review_required: col(row, "review_required")?,
            workflow_required: col(row, "workflow_required")?,
            base_revision: col(row, "base_revision")?,
            workflow_id: col(row, "workflow_id")?,
            root_task_id: task_id,
            replay: None,
        };
        let _: uuid::Uuid = col(row, "correlation_id")?;
        Ok(Some(task))
    }

    fn control_receipt(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Option<ResumeControlReceipt>, forge_work::WorkError> {
        let receipt_params: &[&(dyn ToSql + Sync)] = &[
            &self.store.owner,
            &project_alias,
            &task_id,
            &idempotency_key,
        ];
        let receipts = self
            .tx
            .query_rows(
                "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4",
                receipt_params,
            )
            .map_err(work_err)?;
        let Some(receipt) = receipts.first() else {
            return Ok(None);
        };
        Ok(Some(ResumeControlReceipt {
            action: col(receipt, "action")?,
            intent_digest: col(receipt, "intent_digest")?,
            receipt_json: col(receipt, "receipt_json")?,
        }))
    }

    fn outcome_for(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        receipt_revision: i64,
        replayed: bool,
    ) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
        outcome_for(
            self.tx,
            &self.store.owner,
            project_alias,
            task_id,
            receipt_revision,
            replayed,
        )
    }

    fn any_publication_exists(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
    ) -> Result<bool, forge_work::WorkError> {
        Ok(!self
            .tx
            .query_rows(
                "SELECT 1 FROM forge_agent.coding_publications WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3",
                &[&self.store.owner, &project_alias, &task_id],
            )
            .map_err(work_err)?
            .is_empty())
    }

    fn publication_busy(&mut self, task: &ControlTask) -> Result<bool, forge_work::WorkError> {
        publication_busy(self.tx, self.store, task)
    }

    fn reviews_for_attempt(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Uuid,
    ) -> Result<Vec<ResumeReviewRow>, forge_work::WorkError> {
        let reviews = self
            .tx
            .query_rows(
                "SELECT review_id,attempt_id,status,reason,candidate_commit FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4 FOR UPDATE",
                &[&self.store.owner, &project_alias, &task_id, &attempt_id],
            )
            .map_err(work_err)?;
        let mut out = Vec::with_capacity(reviews.len());
        for review in &reviews {
            out.push(ResumeReviewRow {
                review_id: col(review, "review_id")?,
                attempt_id: col(review, "attempt_id")?,
                status: col(review, "status")?,
                reason: col(review, "reason")?,
                candidate_commit: col(review, "candidate_commit")?,
            });
        }
        Ok(out)
    }

    fn reconciliation_receipt(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        receipt_id: Uuid,
    ) -> Result<Option<ResumeReconciliationReceipt>, forge_work::WorkError> {
        let rec_params: &[&(dyn ToSql + Sync)] =
            &[&self.store.owner, &project_alias, &task_id, &receipt_id];
        let recs = self
            .tx
            .query_rows(
                "SELECT receipt_id, attempt_id, task_revision, workspace_digest FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND receipt_id=$4",
                rec_params,
            )
            .map_err(work_err)?;
        let Some(rec) = recs.first() else {
            return Ok(None);
        };
        Ok(Some(ResumeReconciliationReceipt {
            attempt_id: col(rec, "attempt_id")?,
            task_revision: col(rec, "task_revision")?,
            workspace_digest: col(rec, "workspace_digest")?,
        }))
    }

    fn attempt_reservation(
        &mut self,
        project_alias: &str,
        task_id: Uuid,
        attempt_id: Option<Uuid>,
    ) -> Result<AttemptReservation, forge_work::WorkError> {
        let reservation_params: &[&(dyn ToSql + Sync)] =
            &[&self.store.owner, &project_alias, &task_id, &attempt_id];
        let reservations = self
            .tx
            .query_rows(
                "SELECT count(*) FILTER (WHERE reservation_active OR lease_expires_at IS NOT NULL) AS reserved, bool_or(attempt_id = $4 AND phase = 'stopped') AS attempt_stopped FROM forge_agent.coding_attempts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3",
                reservation_params,
            )
            .map_err(work_err)?;
        let reservation = reservations
            .first()
            .ok_or_else(|| forge_work::WorkError::store("attempt reservation missing"))?;
        let reserved: i64 = reservation
            .try_get("reserved")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        let attempt_stopped: Option<bool> = reservation
            .try_get("attempt_stopped")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        Ok(AttemptReservation {
            reserved,
            attempt_stopped,
        })
    }

    fn pending_count(&mut self, project_alias: &str) -> Result<i64, forge_work::WorkError> {
        let count_params: &[&(dyn ToSql + Sync)] = &[&self.store.owner, &project_alias];
        let counts = self
            .tx
            .query_rows(
                "SELECT count(*) AS pending FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND status IN ('queued','running','cancel_requested')",
                count_params,
            )
            .map_err(work_err)?;
        counts
            .first()
            .ok_or_else(|| forge_work::WorkError::store("pending count missing"))?
            .try_get("pending")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))
    }

    fn pinned_recipe(
        &mut self,
        project_alias: &str,
        recipe_digest: &str,
    ) -> Result<Option<Value>, forge_work::WorkError> {
        pinned_recipe_for(self.tx, self.store, project_alias, recipe_digest)
    }

    fn update_task_resumed(
        &mut self,
        update: &ResumeTaskUpdate<'_>,
    ) -> Result<Option<i64>, forge_work::WorkError> {
        let update_params: &[&(dyn ToSql + Sync)] = &[
            &update.agent_profile,
            update.recipe_document,
            &update.recipe_digest,
            &update.workspace_digest,
            &update.note,
            &update.review_required,
            &self.store.owner,
            &update.project_alias,
            &update.task_id,
            &update.expected_revision,
        ];
        let updated = self
            .tx
            .query_rows(
                "UPDATE forge_agent.coding_tasks SET status='queued', revision=revision+1, agent_profile=$1, pinned_recipe=$2, recipe_digest=$3, resume_workspace_digest=$4, cancelled_at=NULL, legacy_resume_note=$5, review_required=$6, updated_at=clock_timestamp() WHERE owner_id=$7 AND project_alias=$8 AND id=$9 AND revision=$10 RETURNING revision",
                update_params,
            )
            .map_err(work_err)?;
        let Some(row) = updated.first() else {
            return Ok(None);
        };
        let new_revision: i64 = row
            .try_get("revision")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        Ok(Some(new_revision))
    }

    fn insert_resumed_event(
        &mut self,
        request: &forge_work::work_requests::ResumeRequest,
        payload: Value,
    ) -> Result<(), forge_work::WorkError> {
        insert_event(
            self.tx,
            &self.store.owner,
            &request.project_alias,
            request.task_id,
            "resumed",
            payload,
            crate::work_rows::EventOptions {
                actor: &request.actor,
                cause: None,
                first: false,
            },
        )
    }

    fn insert_resume_receipt(
        &mut self,
        request: &forge_work::work_requests::ResumeRequest,
        intent: &str,
        new_revision: i64,
        receipt: &Value,
    ) -> Result<(), forge_work::WorkError> {
        let insert_params: &[&(dyn ToSql + Sync)] = &[
            &self.store.owner,
            &request.project_alias,
            &request.task_id,
            &request.idempotency_key,
            &intent,
            &request.expected_revision,
            &new_revision,
            &receipt,
        ];
        self.tx
            .execute_count(
                "INSERT INTO forge_agent.coding_control_receipts (owner_id, project_alias, task_id, action, idempotency_key, intent_digest, base_revision, result_revision, receipt_json) VALUES ($1, $2, $3, 'resume', $4, $5, $6, $7, $8)",
                insert_params,
            )
            .map_err(work_err)?;
        Ok(())
    }

    fn notify(&mut self) -> Result<(), forge_work::WorkError> {
        notify(self.tx)
    }
}

/// Public resume retains receipt-first replay but fresh managed-workflow
/// transitions require the server-only capability on the same SQL handle.
pub(crate) fn resume(
    store: &PgWorkStore,
    request: &forge_work::work_requests::ResumeRequest,
) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
    let intent = prepare_resume(request)?;
    run_tx(store, |tx| apply_resume(tx, store, request, &intent, None))
}
fn prepare_resume(
    request: &forge_work::work_requests::ResumeRequest,
) -> Result<String, forge_work::WorkError> {
    if !(1..=MAX_REVISION).contains(&request.expected_revision) || request.note.len() > 2048 {
        return Err(forge_work::WorkError::rejected(400, "invalid_request"));
    }
    Ok(forge_work::control_replay::resume(request).intent_digest)
}
pub(crate) fn resume_in_tx(
    tx: &mut crate::tx::Tx<'_, '_>,
    store: &PgWorkStore,
    request: &forge_work::work_requests::ResumeRequest,
    permit: &crate::work_transition::ValidatedTransition,
) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
    crate::work_common::require_project(store, &request.project_alias)?;
    let intent = prepare_resume(request)?;
    apply_resume(tx, store, request, &intent, Some(permit))
}
fn apply_resume(
    tx: &mut crate::tx::Tx<'_, '_>,
    store: &PgWorkStore,
    request: &forge_work::work_requests::ResumeRequest,
    intent: &str,
    permit: Option<&crate::work_transition::ValidatedTransition>,
) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
    let mut port = PgResumePort { tx, store };
    apply_resume_with_port(&mut port, request, intent, permit)
}

fn apply_resume_with_port(
    port: &mut impl ResumePort,
    request: &forge_work::work_requests::ResumeRequest,
    intent: &str,
    permit: Option<&crate::work_transition::ValidatedTransition>,
) -> Result<forge_work::ControlOutcome, forge_work::WorkError> {
    port.lock_project(&request.project_alias)?;
    let task = port
        .load_task_for_update(&request.project_alias, request.task_id)?
        .ok_or_else(|| forge_work::WorkError::not_found("task"))?;
    if !request.allowed_modes.iter().any(|mode| mode == &task.mode) {
        return Err(forge_work::WorkError::rejected(403, "denied"));
    }
    if let Some(receipt) = port.control_receipt(
        &request.project_alias,
        request.task_id,
        &request.idempotency_key,
    )? {
        if receipt.action != "resume" || receipt.intent_digest != intent {
            return Err(forge_work::WorkError::rejected(409, "idempotency_conflict"));
        }
        let revision = receipt
            .receipt_json
            .get("revision")
            .and_then(Value::as_i64)
            .unwrap_or(request.expected_revision + 1);
        return port
            .outcome_for(&request.project_alias, request.task_id, revision, true)
            .map(|outcome| outcome.with_recorded_receipt(receipt.receipt_json));
    }
    crate::work_transition::require_in_scope(
        port.tx_scope_id(),
        port.owner(),
        crate::work_transition::Target {
            project: &request.project_alias,
            task: request.task_id,
            revision: task.revision,
            workflow_required: task.workflow_required,
        },
        crate::work_transition::Operation::Resume,
        permit,
    )?;
    if task.revision != request.expected_revision || request.expected_revision >= MAX_REVISION {
        return Err(forge_work::WorkError::rejected(409, "revision_conflict"));
    }
    let review_exception = permit.and_then(|permit| permit.review_exception());
    let publication_conflict = if review_exception.is_some() {
        port.any_publication_exists(&request.project_alias, request.task_id)?
    } else {
        port.publication_busy(&task)?
    };
    if publication_conflict {
        return Err(forge_work::WorkError::rejected(409, "reconcile_required"));
    }
    if task.review_required && task.mode == "implement" {
        if let Some(attempt_id) = task.latest_attempt_id {
            let reviews =
                port.reviews_for_attempt(&request.project_alias, request.task_id, attempt_id)?;
            let allowed = match (review_exception, reviews.as_slice()) {
                (Some((review_id, bound_attempt)), [review]) => {
                    review.review_id == review_id
                        && review.attempt_id == bound_attempt
                        && review.status == "handoff"
                        && review.reason.as_deref() == Some("no_source_changes")
                        && review.candidate_commit.is_none()
                }
                (None, []) => true,
                _ => false,
            };
            if !allowed {
                return Err(forge_work::WorkError::rejected(409, "not_reviewable"));
            }
        }
    }
    if (task.mode == "plan" && task.status == "awaiting_review")
        || NON_RESUMABLE.contains(&task.status.as_str())
        || task.latest_attempt_id.is_none()
    {
        return Err(forge_work::WorkError::rejected(409, "reconcile_required"));
    }
    let reconcile_required = || forge_work::WorkError::rejected(409, "reconcile_required");
    let rec = port
        .reconciliation_receipt(
            &request.project_alias,
            request.task_id,
            request.reconciliation_receipt_id,
        )?
        .ok_or_else(reconcile_required)?;
    let workspace_digest = rec.workspace_digest;
    if rec.task_revision != task.revision || Some(rec.attempt_id) != task.latest_attempt_id {
        return Err(forge_work::WorkError::rejected(409, "stale_reconciliation"));
    }
    let reservation = port.attempt_reservation(
        &request.project_alias,
        request.task_id,
        task.latest_attempt_id,
    )?;
    if reservation.reserved > 0 || reservation.attempt_stopped != Some(true) {
        return Err(reconcile_required());
    }
    let pending = port.pending_count(&request.project_alias)?;
    if pending >= port.max_pending() {
        return Err(forge_work::WorkError::rejected(503, "queue_full"));
    }
    let recipe_document = match permit {
        Some(permit) => permit.recipe(&request.recipe_digest, &task.mode)?,
        None => port
            .pinned_recipe(&request.project_alias, &request.recipe_digest)?
            .ok_or_else(|| forge_work::WorkError::rejected(503, "unavailable"))?,
    };
    let review_required = task.mode == "implement";
    let new_revision = port
        .update_task_resumed(&ResumeTaskUpdate {
            project_alias: &request.project_alias,
            task_id: request.task_id,
            expected_revision: request.expected_revision,
            agent_profile: &request.agent_profile,
            recipe_document: &recipe_document,
            recipe_digest: &request.recipe_digest,
            workspace_digest: &workspace_digest,
            note: &request.note,
            review_required,
        })?
        .ok_or_else(|| forge_work::WorkError::rejected(409, "revision_conflict"))?;
    let receipt = serde_json::json!({
        "project_alias": request.project_alias,
        "task_id": request.task_id.to_string(),
        "base_revision": request.expected_revision,
        "revision": new_revision,
        "status": "queued",
        "recipe_digest": request.recipe_digest,
    });
    let mut event_payload = serde_json::json!({
        "base_revision": request.expected_revision,
        "revision": new_revision,
        "agent_profile": request.agent_profile,
        "recipe_digest": request.recipe_digest,
        "reconciliation_receipt_id": request.reconciliation_receipt_id.to_string(),
        "workspace_digest": workspace_digest,
    });
    if !request.note.is_empty() {
        event_payload["note"] = Value::String(request.note.clone());
    }
    port.insert_resumed_event(request, event_payload)?;
    port.insert_resume_receipt(request, intent, new_revision, &receipt)?;
    port.notify()?;
    port.outcome_for(&request.project_alias, request.task_id, new_revision, false)
        .map(|outcome| outcome.with_recorded_receipt(receipt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_work::work_actors::{Actor, ActorKind};
    use forge_work::work_requests::ResumeRequest;
    use forge_work::{ControlOutcome, TaskSummary, WorkError};

    struct MemoryResumePort {
        owner: String,
        max_pending: i64,
        task: Option<ControlTask>,
        agent_profile: String,
        recipe_digest: String,
        cancelled_at: Option<String>,
        publication_busy: bool,
        reconciliation_receipt: Option<(Uuid, ResumeReconciliationReceipt)>,
        attempt_reservation: AttemptReservation,
        pending_count: i64,
        pinned_recipe: Option<Value>,
        events: Vec<(String, Value)>,
        control_receipts: Vec<(String, String, Value)>,
    }

    impl MemoryResumePort {
        fn new_cancelled(workflow_required: bool, latest_attempt_id: Option<Uuid>) -> Self {
            let task_id = Uuid::from_u128(101);
            let workflow_id = workflow_required.then_some(Uuid::from_u128(202));
            let recipe_digest = "c".repeat(64);
            Self {
                owner: "incident-i1b".to_string(),
                max_pending: 32,
                task: Some(ControlTask {
                    task_id,
                    project_alias: "homelab".to_string(),
                    status: "cancelled".to_string(),
                    mode: if workflow_required {
                        "plan".to_string()
                    } else {
                        "implement".to_string()
                    },
                    plan_decision_id: None,
                    revision: 3,
                    latest_attempt_id,
                    review_required: !workflow_required,
                    workflow_required,
                    base_revision: "a".repeat(40),
                    workflow_id,
                    root_task_id: task_id,
                    replay: None,
                }),
                agent_profile: "codex-author".to_string(),
                recipe_digest,
                cancelled_at: Some("2026-11-29T00:00:00Z".to_string()),
                publication_busy: false,
                reconciliation_receipt: None,
                attempt_reservation: AttemptReservation {
                    reserved: 0,
                    attempt_stopped: None,
                },
                pending_count: 0,
                pinned_recipe: Some(serde_json::json!({
                    "version": 2,
                    "backend": "codex",
                    "model": "gpt-5",
                    "resource_profile": "forge-coding-v10",
                    "mode": "implement",
                    "generation_token_limit": Value::Null,
                    "policy_digest": "b".repeat(64),
                })),
                events: Vec::new(),
                control_receipts: Vec::new(),
            }
        }

        fn resume_request(&self, receipt_id: Uuid) -> ResumeRequest {
            let task = self.task.as_ref().expect("seeded task");
            ResumeRequest {
                project_alias: task.project_alias.clone(),
                task_id: task.task_id,
                expected_revision: task.revision,
                idempotency_key: "pin-i1b-resume".to_string(),
                agent_profile: self.agent_profile.clone(),
                reconciliation_receipt_id: receipt_id,
                note: "pinpoint resume".to_string(),
                allowed_modes: vec!["plan".to_string(), "implement".to_string()],
                recipe_digest: self.recipe_digest.clone(),
                actor: Actor::new(ActorKind::Operator, self.owner.clone()),
            }
        }
    }

    impl ResumePort for MemoryResumePort {
        fn owner(&self) -> &str {
            &self.owner
        }

        fn max_pending(&self) -> i64 {
            self.max_pending
        }

        fn tx_scope_id(&self) -> u64 {
            1
        }

        fn lock_project(&mut self, _project_alias: &str) -> Result<(), WorkError> {
            Ok(())
        }

        fn load_task_for_update(
            &mut self,
            project_alias: &str,
            task_id: Uuid,
        ) -> Result<Option<ControlTask>, WorkError> {
            Ok(self
                .task
                .as_ref()
                .filter(|t| t.project_alias == project_alias && t.task_id == task_id)
                .map(|t| ControlTask {
                    task_id: t.task_id,
                    project_alias: t.project_alias.clone(),
                    status: t.status.clone(),
                    mode: t.mode.clone(),
                    plan_decision_id: t.plan_decision_id,
                    revision: t.revision,
                    latest_attempt_id: t.latest_attempt_id,
                    review_required: t.review_required,
                    workflow_required: t.workflow_required,
                    base_revision: t.base_revision.clone(),
                    workflow_id: t.workflow_id,
                    root_task_id: t.root_task_id,
                    replay: None,
                }))
        }

        fn control_receipt(
            &mut self,
            _project_alias: &str,
            _task_id: Uuid,
            _idempotency_key: &str,
        ) -> Result<Option<ResumeControlReceipt>, WorkError> {
            Ok(None)
        }

        fn outcome_for(
            &mut self,
            _project_alias: &str,
            _task_id: Uuid,
            _receipt_revision: i64,
            replayed: bool,
        ) -> Result<ControlOutcome, WorkError> {
            let task = self.task.as_ref().expect("seeded task");
            Ok(ControlOutcome {
                receipt_id: Uuid::from_u128(999),
                task: TaskSummary {
                    task_id: task.task_id,
                    correlation_id: Uuid::from_u128(102),
                    project_alias: task.project_alias.clone(),
                    base_revision: task.base_revision.clone(),
                    mode: task.mode.clone(),
                    agent_profile: self.agent_profile.clone(),
                    recipe_digest: self.recipe_digest.clone(),
                    status: task.status.clone(),
                    revision: task.revision,
                    created_at: "2026-11-29T00:00:00Z".to_string(),
                    title: None,
                    task_kind: "feature".to_string(),
                    defect: None,
                    filed_defects: Vec::new(),
                    workflow_required: Some(task.workflow_required),
                    workflow_phase: task.workflow_required.then(|| "plan".to_string()),
                    updated_at: Some("2026-11-29T00:01:00Z".to_string()),
                    workflow_enabled: task.workflow_required.then_some(true),
                    delivery: None,
                    retry_event: None,
                },
                replayed,
                recorded_receipt: None,
            })
        }

        fn any_publication_exists(
            &mut self,
            _project_alias: &str,
            _task_id: Uuid,
        ) -> Result<bool, WorkError> {
            Ok(false)
        }

        fn publication_busy(&mut self, _task: &ControlTask) -> Result<bool, WorkError> {
            Ok(self.publication_busy)
        }

        fn reviews_for_attempt(
            &mut self,
            _project_alias: &str,
            _task_id: Uuid,
            _attempt_id: Uuid,
        ) -> Result<Vec<ResumeReviewRow>, WorkError> {
            Ok(Vec::new())
        }

        fn reconciliation_receipt(
            &mut self,
            _project_alias: &str,
            _task_id: Uuid,
            receipt_id: Uuid,
        ) -> Result<Option<ResumeReconciliationReceipt>, WorkError> {
            Ok(self
                .reconciliation_receipt
                .as_ref()
                .filter(|(id, _)| *id == receipt_id)
                .map(|(_, rec)| ResumeReconciliationReceipt {
                    attempt_id: rec.attempt_id,
                    task_revision: rec.task_revision,
                    workspace_digest: rec.workspace_digest.clone(),
                }))
        }

        fn attempt_reservation(
            &mut self,
            _project_alias: &str,
            _task_id: Uuid,
            _attempt_id: Option<Uuid>,
        ) -> Result<AttemptReservation, WorkError> {
            Ok(AttemptReservation {
                reserved: self.attempt_reservation.reserved,
                attempt_stopped: self.attempt_reservation.attempt_stopped,
            })
        }

        fn pending_count(&mut self, _project_alias: &str) -> Result<i64, WorkError> {
            Ok(self.pending_count)
        }

        fn pinned_recipe(
            &mut self,
            _project_alias: &str,
            recipe_digest: &str,
        ) -> Result<Option<Value>, WorkError> {
            Ok(if recipe_digest == self.recipe_digest {
                self.pinned_recipe.clone()
            } else {
                None
            })
        }

        fn update_task_resumed(
            &mut self,
            update: &ResumeTaskUpdate<'_>,
        ) -> Result<Option<i64>, WorkError> {
            let task = self.task.as_mut().expect("seeded task");
            if task.task_id != update.task_id || task.revision != update.expected_revision {
                return Ok(None);
            }
            task.status = "queued".to_string();
            task.revision += 1;
            task.review_required = update.review_required;
            self.agent_profile = update.agent_profile.to_string();
            self.recipe_digest = update.recipe_digest.to_string();
            self.cancelled_at = None;
            Ok(Some(task.revision))
        }

        fn insert_resumed_event(
            &mut self,
            _request: &ResumeRequest,
            payload: Value,
        ) -> Result<(), WorkError> {
            self.events.push(("resumed".to_string(), payload));
            Ok(())
        }

        fn insert_resume_receipt(
            &mut self,
            request: &ResumeRequest,
            _intent: &str,
            _new_revision: i64,
            receipt: &Value,
        ) -> Result<(), WorkError> {
            self.control_receipts.push((
                "resume".to_string(),
                request.idempotency_key.clone(),
                receipt.clone(),
            ));
            Ok(())
        }

        fn notify(&mut self) -> Result<(), WorkError> {
            Ok(())
        }
    }

    #[test]
    fn i1b_cancelled_workflow_task_resume_rejected_not_reviewable() {
        let mut port = MemoryResumePort::new_cancelled(true, None);
        let request = port.resume_request(Uuid::from_u128(303));
        let intent = prepare_resume(&request).unwrap();

        let err = apply_resume_with_port(&mut port, &request, &intent, None).unwrap_err();

        assert!(
            matches!(err, WorkError::Rejected { status: 409, ref code } if code == "not_reviewable"),
            "expected 409 not_reviewable, got {err:?}"
        );
        assert_eq!(port.task.as_ref().unwrap().status, "cancelled");
        assert!(port.cancelled_at.is_some());
        assert!(port.events.is_empty());
    }

    #[test]
    fn i1b_cancelled_standalone_task_without_attempt_rejected_reconcile_required() {
        let mut port = MemoryResumePort::new_cancelled(false, None);
        let request = port.resume_request(Uuid::from_u128(303));
        let intent = prepare_resume(&request).unwrap();

        let err = apply_resume_with_port(&mut port, &request, &intent, None).unwrap_err();

        assert!(
            matches!(err, WorkError::Rejected { status: 409, ref code } if code == "reconcile_required"),
            "expected 409 reconcile_required, got {err:?}"
        );
        assert_eq!(port.task.as_ref().unwrap().status, "cancelled");
        assert!(port.cancelled_at.is_some());
        assert!(port.events.is_empty());
    }

    #[test]
    fn i1b_cancelled_standalone_task_with_stopped_attempt_and_receipt_resumes_to_queued() {
        let attempt_id = Uuid::from_u128(404);
        let receipt_id = Uuid::from_u128(505);
        let mut port = MemoryResumePort::new_cancelled(false, Some(attempt_id));
        port.attempt_reservation = AttemptReservation {
            reserved: 0,
            attempt_stopped: Some(true),
        };
        port.reconciliation_receipt = Some((
            receipt_id,
            ResumeReconciliationReceipt {
                attempt_id,
                task_revision: 3,
                workspace_digest: "d".repeat(64),
            },
        ));
        let request = port.resume_request(receipt_id);
        let intent = prepare_resume(&request).unwrap();

        let outcome = apply_resume_with_port(&mut port, &request, &intent, None).unwrap();

        assert_eq!(outcome.task.status, "queued");
        assert_eq!(outcome.task.revision, 4);
        assert!(!outcome.replayed);
        assert_eq!(port.task.as_ref().unwrap().status, "queued");
        assert_eq!(port.task.as_ref().unwrap().revision, 4);
        assert!(port.cancelled_at.is_none());
        assert_eq!(port.events.len(), 1);
        assert_eq!(port.events[0].0, "resumed");
        assert_eq!(port.control_receipts.len(), 1);
        assert_eq!(port.control_receipts[0].0, "resume");
    }
}
