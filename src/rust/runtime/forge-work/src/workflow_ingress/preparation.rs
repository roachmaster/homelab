use serde_json::{json, Value};
use uuid::Uuid;

use crate::decision_requests::{ReviewDecideRequest, ReviewDecision};
use crate::execution_policy::sha256_canonical;
use crate::pinned_recipe::PinnedRecipe;
use crate::work_error::WorkError;
use crate::workflow::{coordinator_actor, int_of, mismatch, present, text, uuid_of, WorkflowStore};

use super::*;

impl WorkflowStore {
    /// retry_preparation: retry the known linked-base
    /// preparation defect using existing infrastructure
    /// budget.
    #[allow(clippy::too_many_arguments)]
    pub fn retry_preparation(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        reconciliation_receipt_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Value, WorkError> {
        self.require_project(project_alias)?;
        if expected_revision < 1 || !valid_key(idempotency_key) {
            return Err(invalid());
        }
        let project = project_alias.to_string();
        let idem = idempotency_key.to_string();
        let note = format!(
            "Retry exact stopped candidate preparation after the linked-base import fix; reconciliation={reconciliation_receipt_id}"
        );
        let intent = sha256_canonical(&json!({
            "action": "review_decide",
            "project_alias": project,
            "task_id": task_id.to_string(),
            "expected_revision": expected_revision,
            "review_id": review_id.to_string(),
            "decision": "retry_infrastructure",
            "agent_profile": Value::Null,
            "note": note,
            "findings": [],
            "verified_finding_ids": [],
        }));
        self.tx_factory().run(false, &mut |tx| {
            tx.project_lock(&project)?;
            let task = tx
                .task_in_project(&project, task_id, true)?
                .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
            if let Some(prior) = tx.control_receipt(&project, task_id, &idem)? {
                if text(&prior, "action") != "review_decide"
                    || text(&prior, "intent_digest") != intent
                {
                    return Err(WorkError::rejected(409, "idempotency_conflict"));
                }
                return Ok(prior["receipt_json"].clone());
            }
            if tx.owner_continuation_used(uuid_of(&task, "workflow_id"))? {
                return Err(not_reviewable());
            }
            let review_row = tx.review_row(review_id, true)?;
            let workflow =
                workflow_in_project(self, tx, uuid_of(&task, "workflow_id"), &project, true)?;
            let workflow = match workflow {
                Some(workflow) => workflow,
                None => return Err(not_reviewable()),
            };
            self.current_policy(tx, &workflow)?;
            let snapshot = self.snapshot_of(&workflow)?;
            let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_implement", self.native())
                .map_err(WorkError::store)?;
            let review_row = match review_row {
                Some(row) => row,
                None => return Err(not_reviewable()),
            };
            if text(&workflow, "phase") != "escalated"
                || workflow["enabled"].as_bool() != Some(false)
                || text(&workflow, "escalation_reason") != "publication_command_failed"
                || int_of(&task, "revision") != expected_revision
                || text(&task, "status") != "awaiting_review"
                || text(&task, "mode") != "implement"
                || task["workflow_required"].as_bool() != Some(true)
                || present(&task, "workflow_review_id")
                || present(&task, "cancelled_at")
                || text(&task, "agent_profile") != text(&snapshot, "author_profile")
                || task["pinned_recipe"] != recipe.to_dict()
                || text(&task, "recipe_digest") != recipe.digest
                || !present(&task, "parent_task_id")
                || !present(&task, "repair_source_review_id")
                || !present(&task, "scope_plan_decision_id")
                || uuid_of(&review_row, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || int_of(&review_row, "source_revision") != int_of(&task, "revision")
                || review_row["base_revision"] != task["base_revision"]
                || review_row["plan_decision_id"] != task["plan_decision_id"]
                || review_row["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || text(&review_row, "phase") != "local"
                || text(&review_row, "status") != "handoff"
                || text(&review_row, "reason") != "publication_command_failed"
                || present(&review_row, "candidate_commit")
                || uuid_of(&review_row, "reconciliation_receipt_id") != reconciliation_receipt_id
                || review_row["verification"]["checks_passed"].as_bool() != Some(false)
                || review_row["verification"]["checks"] != json!([])
                || review_row["verification"]["cleanup_confirmed"].as_bool() != Some(true)
                || int_of(&review_row, "infrastructure_retries")
                    >= self.repair_limit("max_infrastructure_retries")
            {
                return Err(not_reviewable());
            }
            let failure = &review_row["finish_receipt"];
            let outcome = &failure["outcome"];
            let verified = &outcome["verification"];
            if !present(&review_row, "finish_token")
                || text(failure, "review_id") != review_id.to_string()
                || text(failure, "status") != "handoff"
                || text(outcome, "reason") != "publication_command_failed"
                || present(outcome, "candidate_commit")
                || verified["checks_passed"].as_bool() != Some(false)
                || verified["checks"] != json!([])
                || verified["cleanup_confirmed"].as_bool() != Some(true)
            {
                return Err(not_reviewable());
            }
            let parent = tx.review_row(uuid_of(&task, "repair_source_review_id"), false)?;
            match parent {
                Some(parent)
                    if text(&parent, "owner_id") == self.config().owner
                        && text(&parent, "project_alias") == project
                        && uuid_of(&parent, "task_id") == uuid_of(&task, "parent_task_id")
                        && parent["candidate_commit"] == task["base_revision"]
                        && task["repair_candidate_commit"] == task["base_revision"] => {}
                _ => return Err(mismatch()),
            }
            let receipt_row = tx.receipt_by_id(task_id, reconciliation_receipt_id)?;
            let attempt = tx.attempt(task_id, uuid_of(&task, "latest_attempt_id"))?;
            let (receipt_row, attempt) = match (receipt_row, attempt) {
                (Some(receipt_row), Some(attempt)) => (receipt_row, attempt),
                _ => return Err(reconcile_required()),
            };
            if uuid_of(&receipt_row, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || int_of(&receipt_row, "task_revision") != int_of(&task, "revision")
                || receipt_row["workspace_digest"] != review_row["workspace_digest"]
                || text(&attempt, "phase") != "stopped"
                || attempt["reservation_active"].as_bool() != Some(false)
                || present(&attempt, "lease_expires_at")
                || !present(&attempt, "published_at")
                || attempt["result_sha256"] != review_row["parent_result_sha256"]
                || attempt["pinned_recipe"] != recipe.to_dict()
                || text(&attempt, "recipe_digest") != recipe.digest
                || receipt_row["stop_proof"]["scope_stopped"].as_bool() != Some(true)
                || text(&receipt_row["stop_proof"], "source") != "systemd"
                || text(&receipt_row["stop_proof"], "unit_name") != text(&attempt, "unit_name")
            {
                return Err(reconcile_required());
            }
            tx.artifact(task_id, uuid_of(&task, "latest_attempt_id"))?;
            if tx.workflow_busy(
                uuid_of(&workflow, "workflow_id"),
                crate::workflow_tx::BusyCheck::Preparation,
            )? {
                return Err(reconcile_required());
            }
            if tx.max_review_no(&project, task_id)? != Some(int_of(&review_row, "review_no")) {
                return Err(not_reviewable());
            }
            let workflow_id = uuid_of(&workflow, "workflow_id");
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "checks", "escalation_reason": ""}),
            )?;
            grant_both(self, tx, &workflow, &snapshot)?;
            require_ready(self, tx, &snapshot, &project)?;
            let authority = BoundPreparationRetryAuthority {
                workflow_id,
                task_id,
                attempt_id: uuid_of(&task, "latest_attempt_id"),
                revision: int_of(&task, "revision"),
                review_id,
            };
            authority.validate(&task, "code")?;
            authority.validate_review_decision(ReviewDecision::RetryInfrastructure, review_id)?;
            let receipt = tx.transition(
                crate::workflow_transition::WorkflowTransition::ReviewPreparation {
                    request: &ReviewDecideRequest {
                        project_alias: project.clone(),
                        task_id,
                        expected_revision,
                        review_id,
                        decision: ReviewDecision::RetryInfrastructure,
                        agent_profile: None,
                        note: note.clone(),
                        idempotency_key: idem.clone(),
                        findings: json!([]),
                        verified_finding_ids: Vec::new(),
                        recipe_digest: None,
                        actor: coordinator_actor(),
                    },
                    authority: &authority,
                },
            )?;
            Ok(receipt)
        })
    }

    /// _recover_preparations.
    pub fn recover_preparations(&self) -> Result<(), WorkError> {
        let candidates = self.tx_factory().preparation_candidates()?;
        for candidate in &candidates {
            let result = self.retry_preparation(
                text(candidate, "project_alias"),
                uuid_of(candidate, "id"),
                int_of(candidate, "revision"),
                uuid_of(candidate, "review_id"),
                uuid_of(candidate, "reconciliation_receipt_id"),
                &format!("prepare-retry-{}", text(candidate, "review_id")),
            );
            match result {
                Ok(_) => {}
                Err(WorkError::Rejected { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// defer_source_readiness: once deliver unstarted checks
    /// after a newer trusted source-ready receipt. This
    /// retains spent counters and the task revision; it does
    /// not resume a model, approve source, or retry an
    /// executed check.
    #[allow(clippy::too_many_arguments)]
    pub fn defer_source_readiness(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        review_id: Uuid,
        reconciliation_receipt_id: Uuid,
        idempotency_key: &str,
    ) -> Result<Value, WorkError> {
        self.require_project(project_alias)?;
        if expected_revision < 1 || !valid_key(idempotency_key) {
            return Err(invalid());
        }
        let project = project_alias.to_string();
        let idem = idempotency_key.to_string();
        self.tx_factory().run(false, &mut |tx| {
            tx.project_lock(&project)?;
            let task = tx
                .task_in_project(&project, task_id, true)?
                .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
            let intent = json!({
                "policy": "forge-source-readiness-delivery-v1",
                "max_deliveries": 1,
                "task_id": task_id.to_string(),
                "source_revision": expected_revision,
                "review_id": review_id.to_string(),
                "reconciliation_receipt_id": reconciliation_receipt_id.to_string(),
                "idempotency_key": idem,
            });
            let key = format!("source-readiness-delivery:{review_id}");
            let workflow_id = uuid_of(&task, "workflow_id");
            if let Some(prior) = tx.action_by_source(workflow_id, "decide", &key)? {
                if prior["intent"] != intent {
                    return Err(WorkError::rejected(409, "idempotency_conflict"));
                }
                if text(&prior, "status") != "completed" || !prior["finish_receipt"].is_object() {
                    return Err(reconcile_required());
                }
                return Ok(prior["finish_receipt"]["receipt"].clone());
            }
            if tx.owner_continuation_used(workflow_id)? {
                return Err(not_reviewable());
            }
            let review_row = tx.review_row(review_id, true)?;
            let workflow = workflow_in_project(self, tx, workflow_id, &project, true)?;
            let workflow = match workflow {
                Some(workflow) => workflow,
                None => return Err(not_reviewable()),
            };
            self.current_policy(tx, &workflow)?;
            let snapshot = self.snapshot_of(&workflow)?;
            let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_implement", self.native())
                .map_err(WorkError::store)?;
            let review_row = match review_row {
                Some(row) => row,
                None => return Err(not_reviewable()),
            };
            let infra = int_of(&review_row, "infrastructure_retries");
            let snapshot_limit = int_of(&snapshot["repair_policy"], "max_infrastructure_retries");
            if text(&workflow, "phase") != "escalated"
                || workflow["enabled"].as_bool() != Some(false)
                || text(&workflow, "escalation_reason") != text(&review_row, "reason")
                || !matches!(
                    text(&review_row, "reason"),
                    "review_unavailable" | "workspace_busy"
                )
                || text(&review_row, "phase") != "local"
                || text(&review_row, "status") != "handoff"
                || present(&review_row, "candidate_commit")
                || int_of(&review_row, "source_revision") != expected_revision
                || uuid_of(&review_row, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || review_row["base_revision"] != task["base_revision"]
                || review_row["plan_decision_id"] != task["plan_decision_id"]
                || review_row["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || int_of(&task, "revision") != expected_revision
                || text(&task, "status") != "awaiting_review"
                || text(&task, "mode") != "implement"
                || task["workflow_required"].as_bool() != Some(true)
                || present(&task, "workflow_review_id")
                || present(&task, "cancelled_at")
                || !present(&task, "parent_task_id")
                || !present(&task, "scope_plan_decision_id")
                || text(&task, "agent_profile") != text(&snapshot, "author_profile")
                || task["pinned_recipe"] != recipe.to_dict()
                || text(&task, "recipe_digest") != recipe.digest
                || (infra != snapshot_limit
                    && infra != self.repair_limit("max_infrastructure_retries"))
                || infra < 1
            {
                return Err(not_reviewable());
            }
            let failure = &review_row["finish_receipt"];
            let outcome = &failure["outcome"];
            let verification = &outcome["verification"];
            let typed_busy = text(&review_row, "reason") == "workspace_busy"
                && text(verification, "failure_stage") == "snapshot"
                && text(verification, "exception_type") == "WorkspaceBusyError";
            let legacy_busy = text(&review_row, "reason") == "review_unavailable"
                && verification
                    .as_object()
                    .map(|o| !o.contains_key("failure_stage"))
                    == Some(true)
                && verification
                    .as_object()
                    .map(|o| !o.contains_key("exception_type"))
                    == Some(true);
            if !present(&review_row, "finish_token")
                || text(failure, "review_id") != review_id.to_string()
                || text(failure, "status") != "handoff"
                || text(outcome, "reason") != text(&review_row, "reason")
                || present(outcome, "candidate_commit")
                || !(typed_busy || legacy_busy)
                || verification["checks_passed"].as_bool() != Some(false)
                || verification["checks"] != json!([])
                || verification["cleanup_confirmed"].as_bool() != Some(true)
                || review_row["verification"]["checks_passed"].as_bool() != Some(false)
                || review_row["verification"]["checks"] != json!([])
                || review_row["verification"]["cleanup_confirmed"].as_bool() != Some(true)
            {
                return Err(not_reviewable());
            }
            let receipt_row = tx.receipt_by_id(task_id, reconciliation_receipt_id)?;
            let attempt = tx.attempt(task_id, uuid_of(&task, "latest_attempt_id"))?;
            let (receipt_row, attempt) = match (receipt_row, attempt) {
                (Some(receipt_row), Some(attempt)) => (receipt_row, attempt),
                _ => return Err(reconcile_required()),
            };
            if uuid_of(&receipt_row, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || int_of(&receipt_row, "task_revision") != expected_revision
                || !matches!(
                    (
                        parse_ts(text(&receipt_row, "created_at")),
                        parse_ts(text(&review_row, "updated_at"))
                    ),
                    (Some(created), Some(updated)) if created > updated
                )
                || receipt_row["workspace_digest"] != review_row["workspace_digest"]
                || reconciliation_receipt_id == uuid_of(&review_row, "reconciliation_receipt_id")
                || text(&attempt, "phase") != "stopped"
                || attempt["reservation_active"].as_bool() != Some(false)
                || present(&attempt, "lease_expires_at")
                || !present(&attempt, "published_at")
                || attempt["result_sha256"] != review_row["parent_result_sha256"]
                || attempt["pinned_recipe"] != recipe.to_dict()
                || text(&attempt, "recipe_digest") != recipe.digest
                || receipt_row["stop_proof"]["scope_stopped"].as_bool() != Some(true)
                || text(&receipt_row["stop_proof"], "source") != "systemd"
                || text(&receipt_row["stop_proof"], "unit_name") != text(&attempt, "unit_name")
            {
                return Err(reconcile_required());
            }
            tx.artifact(task_id, uuid_of(&task, "latest_attempt_id"))?;
            if tx.workflow_busy(workflow_id, crate::workflow_tx::BusyCheck::Preparation)? {
                return Err(reconcile_required());
            }
            if tx.max_review_no(&project, task_id)? != Some(int_of(&review_row, "review_no")) {
                return Err(not_reviewable());
            }
            if tx.count_actions_by_source_prefix(workflow_id, None, "source-readiness-delivery:")?
                > 0
            {
                return Err(not_reviewable());
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "checks", "escalation_reason": ""}),
            )?;
            grant_both(self, tx, &workflow, &snapshot)?;
            require_ready(self, tx, &snapshot, &project)?;
            let successor = tx.insert_readiness_successor(
                review_id,
                reconciliation_receipt_id,
                "Deliver stopped source checks after trusted resource-readiness reconciliation.",
            )?;
            let receipt = json!({
                "status": "source_readiness_delivered",
                "project_alias": project,
                "task_id": task_id.to_string(),
                "revision": expected_revision,
                "source_review_id": review_id.to_string(),
                "review_id": successor.to_string(),
                "reconciliation_receipt_id": reconciliation_receipt_id.to_string(),
                "infrastructure_retries": infra,
                "delivery_count": 1,
            });
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": self.config().owner,
                "project_alias": project,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {"status": "source_readiness_delivered", "receipt": receipt},
            }))?;
            tx.insert_event(
                &project,
                task_id,
                "checkpoint",
                receipt.clone(),
                &coordinator_actor(),
                None,
                None,
                false,
            )?;
            tx.notify_jobs()?;
            Ok(receipt)
        })
    }

    /// _recover_source_readiness.
    pub fn recover_source_readiness(&self) -> Result<(), WorkError> {
        let candidates = self.tx_factory().readiness_candidates()?;
        for candidate in &candidates {
            let result = self.defer_source_readiness(
                text(candidate, "project_alias"),
                uuid_of(candidate, "id"),
                int_of(candidate, "revision"),
                uuid_of(candidate, "review_id"),
                uuid_of(candidate, "receipt_id"),
                &format!("source-ready-{}", text(candidate, "review_id")),
            );
            match result {
                Ok(_) => {}
                Err(WorkError::Rejected { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}
