use serde_json::{json, Value};
use uuid::Uuid;

use crate::peer_review::{parse_review_target, parse_review_verdict};
use crate::pinned_recipe::PinnedRecipe;
use crate::superseding_classify::classify_context_transcription;
use crate::work_error::WorkError;
use crate::workflow::{
    coordinator_actor, int_of, mismatch, present, text, uuid_of, WorkflowStore,
    PEER_CORRECTION_POLICY, PEER_WIRE_ERROR, PEER_WIRE_REPLAY_POLICY,
};
use crate::workflow_tx::WorkflowTx;

use super::*;

/// Convert the service's FlowResult into the ingresses'
/// WorkError surface: a PeerReviewError inside admission is
/// not a Rejected, so it propagates as a store failure,
/// exactly as the Python exception escapes the scan driver.
fn flow_work<T>(result: crate::workflow::FlowResult<T>) -> Result<T, WorkError> {
    result.map_err(|error| match error {
        crate::workflow::FlowError::Work(error) => error,
        crate::workflow::FlowError::Peer(_) => WorkError::store("PeerReviewError"),
    })
}

impl WorkflowStore {
    /// _verify_peer_recovery_source: shared source binding,
    /// review-row and quiescence checks for peer recovery.
    /// Returns the awaiting-review coding_reviews row.
    fn verify_peer_recovery_source(
        &self,
        tx: &mut dyn WorkflowTx,
        project: &str,
        workflow: &Value,
        review: &Value,
        source_binding: (&Value, &Value, &Value),
    ) -> Result<Value, WorkError> {
        let (task, critic, target) = source_binding;
        let plan_decision = if present(task, "plan_decision_id") {
            text(task, "plan_decision_id")
        } else {
            text(task, "scope_plan_decision_id")
        };
        if text(target, "reviewer_task_id") != text(critic, "id")
            || text(target, "source_task_id") != text(task, "id")
            || text(target, "source_attempt_id") != text(task, "latest_attempt_id")
            || int_of(target, "source_revision") != int_of(task, "revision")
            || text(target, "workflow_id") != text(workflow, "workflow_id")
            || text(target, "workflow_review_id") != text(review, "workflow_review_id")
            || text(target, "policy_digest") != text(workflow, "policy_digest")
            || text(target, "plan_decision_id") != plan_decision
            || text(target, "review_id") != text(review, "source_review_id")
        {
            return Err(mismatch());
        }
        let review_row = tx
            .review_row(uuid_of(review, "source_review_id"), true)?
            .ok_or_else(not_reviewable)?;
        let verification = &review_row["verification"];
        let checks: Vec<Value> = verification["checks"]
            .as_array()
            .map(|checks| {
                checks
                    .iter()
                    .map(|check| {
                        json!({
                            "check_id": check["check_id"],
                            "status": check["status"],
                            "head_sha": check["head_sha"],
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let toolchain = verification
            .as_object()
            .and_then(|object| object.get("toolchain"))
            .cloned()
            .unwrap_or_else(|| json!("Not reported"));
        let summary = json!({
            "checks_passed": true,
            "toolchain": toolchain,
            "checks": checks,
        });
        if text(&review_row, "owner_id") != self.config().owner
            || text(&review_row, "project_alias") != project
            || uuid_of(&review_row, "task_id") != uuid_of(task, "id")
            || uuid_of(&review_row, "attempt_id") != uuid_of(task, "latest_attempt_id")
            || text(&review_row, "status") != "awaiting_review"
            || review_row["candidate_commit"] != target["candidate_commit"]
            || review_row["gate_manifest_sha256"] != target["gate_manifest_sha256"]
            || verification["checks_passed"].as_bool() != Some(true)
            || verification["cleanup_confirmed"].as_bool() != Some(true)
            || verification["candidate_workspace_digest"] != target["workspace_digest"]
            || verification["integration_base"] != target["integration_base"]
            || summary != target["verification"]
        {
            return Err(not_reviewable());
        }
        if tx.workflow_busy(
            uuid_of(workflow, "workflow_id"),
            crate::workflow_tx::BusyCheck::PeerSource,
        )? {
            return Err(reconcile_required());
        }
        Ok(review_row)
    }

    /// _correct_peer_verdict: supersede a transcription-
    /// defective review with a fresh reviewer round. The
    /// defective verdict is never applied; the old row keeps
    /// its target and verdict bytes and only flips to
    /// 'superseded'.
    #[allow(clippy::too_many_arguments)]
    fn correct_peer_verdict(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        review: &Value,
        task: &Value,
        critic: &Value,
        target: &Value,
        defect: &Value,
        reviewer_attempt_id: Uuid,
        reviewer_result_sha256: &str,
        correction_key: &str,
        correction_intent: &Value,
    ) -> Result<Value, WorkError> {
        if self.superseding_present() && self.retry_events_enabled() {
            return Err(not_reviewable());
        }
        let supersedes = review.as_object().and_then(|object| {
            object
                .get("supersedes_workflow_review_id")
                .map(|value| value.is_null())
        });
        if supersedes != Some(true)
            || review["review_generation"].as_i64() != Some(0)
            || present(review, "supersedes_review_id")
        {
            return Err(not_reviewable());
        }
        self.verify_peer_recovery_source(
            tx,
            text(review, "project_alias"),
            workflow,
            review,
            (task, critic, target),
        )?;
        let review_id = uuid_of(review, "workflow_review_id");
        tx.update_workflow_review(review_id, &json!({"status": "escalated"}))?;
        let generation = int_of(review, "review_generation") + 1;
        let new_id = tx.insert_workflow_review(&json!({
            "workflow_id": review["workflow_id"],
            "owner_id": review["owner_id"],
            "project_alias": review["project_alias"],
            "target_kind": review["target_kind"],
            "source_task_id": review["source_task_id"],
            "source_attempt_id": review["source_attempt_id"],
            "source_result_sha256": review["source_result_sha256"],
            "source_revision": review["source_revision"],
            "source_review_id": review["source_review_id"],
            "candidate_commit": review["candidate_commit"],
            "gate_manifest_sha256": review["gate_manifest_sha256"],
            "supersedes_workflow_review_id": review["workflow_review_id"],
            "review_generation": generation,
            "supersedes_review_id": review["workflow_review_id"],
        }))?;
        tx.update_workflow_review(review_id, &json!({"status": "superseded"}))?;
        let review_action_id = tx.insert_action(&json!({
            "workflow_id": review["workflow_id"],
            "owner_id": self.config().owner,
            "project_alias": review["project_alias"],
            "workflow_review_id": new_id.to_string(),
            "kind": "review",
            "source_key": new_id.to_string(),
        }))?;
        let mut new_review = review.clone();
        new_review["workflow_review_id"] = json!(new_id.to_string());
        for field in [
            "target_json",
            "target_sha256",
            "reviewer_task_id",
            "reviewer_attempt_id",
            "reviewer_result_sha256",
            "verdict_json",
            "verdict_sha256",
        ] {
            new_review[field] = Value::Null;
        }
        new_review["status"] = json!("pending");
        new_review["supersedes_workflow_review_id"] = review["workflow_review_id"].clone();
        new_review["review_generation"] = json!(generation);
        new_review["supersedes_review_id"] = review["workflow_review_id"].clone();
        if review.as_object().map(|o| o.contains_key("diagnostics")) == Some(true) {
            new_review["diagnostics"] = Value::Null;
        }
        let workflow_id = uuid_of(workflow, "workflow_id");
        tx.update_workflow(
            workflow_id,
            &json!({"enabled": true, "phase": "code_review", "escalation_reason": ""}),
        )?;
        let task_key = correction_key.replace(':', "-");
        let admission =
            flow_work(self.admit_reviewer(tx, workflow, &new_review, task, Some(&task_key)))?;
        tx.update_action(
            review_action_id,
            &json!({"status": "completed", "finish_receipt": admission}),
        )?;
        let note = format!(
            "Peer review superseded by correction {new_id}: transcription defect {}; the defective verdict was never applied.",
            text(defect, "check")
        );
        tx.update_task(
            uuid_of(critic, "id"),
            &json!({"status": "completed", "accepted_at": {"$now": true}, "revision": {"$incr": 1}}),
        )?;
        tx.insert_event(
            text(review, "project_alias"),
            uuid_of(critic, "id"),
            "completed",
            json!({"note": note, "superseding_workflow_review_id": new_id.to_string()}),
            &coordinator_actor(),
            None,
            None,
            false,
        )?;
        let snapshot = self.snapshot_of(workflow)?;
        grant_both(self, tx, workflow, &snapshot)?;
        require_ready(self, tx, &snapshot, text(review, "project_alias"))?;
        let receipt = json!({
            "status": "peer_verdict_correction_queued",
            "workflow_id": workflow_id.to_string(),
            "workflow_review_id": review_id.to_string(),
            "superseding_workflow_review_id": new_id.to_string(),
            "reviewer_task_id": admission["task_id"],
            "source_task_id": text(task, "id"),
            "reviewer_attempt_id": reviewer_attempt_id.to_string(),
            "reviewer_result_sha256": reviewer_result_sha256,
            "target_sha256": review["target_sha256"],
            "defect": defect,
        });
        tx.insert_action(&json!({
            "workflow_id": workflow_id.to_string(),
            "owner_id": self.config().owner,
            "project_alias": review["project_alias"],
            "kind": "decide",
            "source_key": correction_key,
            "status": "completed",
            "intent": correction_intent,
            "finish_receipt": {"status": "peer_verdict_correction_queued", "receipt": receipt},
        }))?;
        tx.notify_jobs()?;
        Ok(receipt)
    }

    /// retry_peer_verdict: replay one exact saved code
    /// revision through the ordinary controller. This
    /// compatibility recovery never creates a verdict or
    /// approves code; the original result bytes remain the
    /// source authority.
    #[allow(clippy::too_many_arguments)]
    pub fn retry_peer_verdict(
        &self,
        project_alias: &str,
        workflow_review_id: Uuid,
        expected_revision: i64,
        reviewer_attempt_id: Uuid,
        reviewer_result_sha256: &str,
        target_sha256: &str,
        idempotency_key: &str,
    ) -> Result<Value, WorkError> {
        self.require_project(project_alias)?;
        if expected_revision < 1
            || !valid_key(idempotency_key)
            || !is_digest64(reviewer_result_sha256)
            || !is_digest64(target_sha256)
        {
            return Err(invalid());
        }
        let project = project_alias.to_string();
        let result_sha = reviewer_result_sha256.to_string();
        let target_sha = target_sha256.to_string();
        let idem = idempotency_key.to_string();
        self.tx_factory().run(false, &mut |tx| {
            tx.project_lock(&project)?;
            let found = tx.workflow_review(workflow_review_id, false)?;
            let found = match found {
                Some(row)
                    if text(&row, "owner_id") == self.config().owner
                        && text(&row, "project_alias") == project =>
                {
                    row
                }
                _ => return Err(WorkError::rejected(404, "not_found")),
            };
            let workflow_id = uuid_of(&found, "workflow_id");
            let correction_key = format!("peer-correction-{workflow_review_id}:1");
            let correction_intent = json!({
                "policy": PEER_CORRECTION_POLICY,
                "workflow_review_id": workflow_review_id.to_string(),
                "source_revision": expected_revision,
                "reviewer_attempt_id": reviewer_attempt_id.to_string(),
                "reviewer_result_sha256": result_sha,
                "target_sha256": target_sha,
                "idempotency_key": idem,
            });
            if let Some(prior) = tx.action_by_source(workflow_id, "decide", &correction_key)? {
                if prior["intent"] != correction_intent {
                    return Err(WorkError::rejected(409, "idempotency_conflict"));
                }
                if text(&prior, "status") != "completed" || !prior["finish_receipt"].is_object() {
                    return Err(reconcile_required());
                }
                return Ok(prior["finish_receipt"]["receipt"].clone());
            }
            let key = format!("peer-verdict-replay:{workflow_review_id}:{reviewer_attempt_id}");
            let intent = json!({
                "policy": PEER_WIRE_REPLAY_POLICY,
                "max_replays": 1,
                "workflow_review_id": workflow_review_id.to_string(),
                "source_revision": expected_revision,
                "reviewer_attempt_id": reviewer_attempt_id.to_string(),
                "reviewer_result_sha256": result_sha,
                "target_sha256": target_sha,
                "idempotency_key": idem,
            });
            if let Some(prior) = tx.action_by_source(workflow_id, "decide", &key)? {
                if prior["intent"] != intent {
                    return Err(WorkError::rejected(409, "idempotency_conflict"));
                }
                if text(&prior, "status") != "completed" || !prior["finish_receipt"].is_object() {
                    return Err(reconcile_required());
                }
                return Ok(prior["finish_receipt"]["receipt"].clone());
            }
            let task = tx.task_in_project(&project, uuid_of(&found, "source_task_id"), true)?;
            let critic = tx.task_in_project(&project, uuid_of(&found, "reviewer_task_id"), true)?;
            let review = tx
                .workflow_review(workflow_review_id, true)?
                .ok_or_else(not_reviewable)?;
            let workflow = tx.workflow(workflow_id, true)?.ok_or_else(not_reviewable)?;
            self.current_policy(tx, &workflow)?;
            let snapshot = self.snapshot_of(&workflow)?;
            let (task, critic) = match (task, critic) {
                (Some(task), Some(critic)) => (task, critic),
                _ => return Err(not_reviewable()),
            };
            if text(&workflow, "phase") != "escalated"
                || workflow["enabled"].as_bool() != Some(false)
                || text(&workflow, "escalation_reason") != PEER_WIRE_ERROR
                || text(&review, "status") != "escalated"
                || text(&review, "target_kind") != "code"
                || text(&review, "target_sha256") != target_sha
                || uuid_of(&task, "workflow_id") != workflow_id
                || uuid_of(&critic, "workflow_id") != workflow_id
                || int_of(&task, "revision") != expected_revision
                || int_of(&task, "revision") != int_of(&review, "source_revision")
                || uuid_of(&task, "latest_attempt_id") != uuid_of(&review, "source_attempt_id")
                || text(&task, "status") != "awaiting_review"
                || text(&task, "mode") != "implement"
                || present(&task, "workflow_review_id")
                || task["workflow_required"].as_bool() != Some(true)
                || text(&critic, "status") != "awaiting_review"
                || text(&critic, "mode") != "review"
                || critic["workflow_required"].as_bool() != Some(true)
                || uuid_of(&critic, "latest_attempt_id") != reviewer_attempt_id
                || uuid_of(&critic, "workflow_review_id") != workflow_review_id
                || text(&critic, "review_target_sha256") != target_sha
                || present(&task, "cancelled_at")
                || present(&critic, "cancelled_at")
            {
                return Err(not_reviewable());
            }
            for (row, profile, entry) in [
                (&task, "author_profile", "author_implement"),
                (&critic, "reviewer_profile", "reviewer_review"),
            ] {
                let recipe = PinnedRecipe::from_snapshot(&snapshot, entry, self.native())
                    .map_err(WorkError::store)?;
                if text(row, "agent_profile") != text(&snapshot, profile)
                    || row["pinned_recipe"] != recipe.to_dict()
                    || text(row, "recipe_digest") != recipe.digest
                {
                    return Err(mismatch());
                }
                let attempt = tx.attempt(uuid_of(row, "id"), uuid_of(row, "latest_attempt_id"))?;
                let receipt_row = tx.receipt_for_attempt(
                    uuid_of(row, "id"),
                    uuid_of(row, "latest_attempt_id"),
                    int_of(row, "revision"),
                )?;
                let attempt = match attempt {
                    Some(attempt) => attempt,
                    None => return Err(reconcile_required()),
                };
                let stop_proof = match &receipt_row {
                    Some(receipt_row) => receipt_row["stop_proof"].clone(),
                    None => return Err(reconcile_required()),
                };
                if text(&attempt, "phase") != "stopped"
                    || attempt["reservation_active"].as_bool() != Some(false)
                    || present(&attempt, "lease_expires_at")
                    || !present(&attempt, "published_at")
                    || attempt["pinned_recipe"] != recipe.to_dict()
                    || text(&attempt, "recipe_digest") != recipe.digest
                    || stop_proof["scope_stopped"].as_bool() != Some(true)
                    || text(&stop_proof, "source") != "systemd"
                    || text(&stop_proof, "unit_name") != text(&attempt, "unit_name")
                {
                    return Err(reconcile_required());
                }
            }
            let source = tx.artifact(uuid_of(&task, "id"), uuid_of(&task, "latest_attempt_id"))?;
            let result = tx.artifact(uuid_of(&critic, "id"), reviewer_attempt_id)?;
            if text(&source, "result_sha256") != text(&review, "source_result_sha256")
                || text(&result, "result_sha256") != result_sha
            {
                return Err(mismatch());
            }
            let target = parse_review_target(text(&review, "target_json").as_bytes(), &target_sha)
                .map_err(|_| mismatch())?;
            if let Some(defect) = classify_context_transcription(text(&result, "content"), &target)
            {
                return self.correct_peer_verdict(
                    tx,
                    &workflow,
                    &review,
                    &task,
                    &critic,
                    &target,
                    &defect,
                    reviewer_attempt_id,
                    &result_sha,
                    &correction_key,
                    &correction_intent,
                );
            }
            parse_review_verdict(text(&result, "content").as_bytes(), &target)
                .map_err(|_| mismatch())?;
            let review_row = self.verify_peer_recovery_source(
                tx,
                &project,
                &workflow,
                &review,
                (&task, &critic, &target),
            )?;
            let action_key = format!("{reviewer_attempt_id}:{result_sha}");
            let action = tx.action_by_source_review(
                workflow_id,
                workflow_review_id,
                "decide",
                &action_key,
                true,
            )?;
            let action = match action {
                Some(action)
                    if text(&action, "status") == "handoff"
                        && !action["finish_receipt"].is_object()
                        && action["finish_receipt"].is_null()
                        && !action["intent"].is_object()
                        && action["intent"].is_null() =>
                {
                    action
                }
                _ => return Err(not_reviewable()),
            };
            if tx.count_actions_by_source_prefix(
                workflow_id,
                Some("decide"),
                "peer-verdict-replay:",
            )? > 0
            {
                return Err(not_reviewable());
            }
            if !self.retry_events_enabled() {
                let limit = self.retry_limit(tx, &workflow, "max_code_revisions")?;
                let root = if present(&task, "repair_root_task_id") {
                    uuid_of(&task, "repair_root_task_id")
                } else {
                    uuid_of(&task, "id")
                };
                let budget = tx.budget(&project, root)?;
                let budget_exhausted = budget.as_ref().map(|budget| {
                    int_of(budget, "repair_rounds") >= limit
                        || int_of(budget, "stagnant_rounds")
                            >= int_of(&budget["policy"], "max_stagnant_rounds")
                });
                if int_of(&review_row, "round") >= limit || budget_exhausted == Some(true) {
                    return Err(not_reviewable());
                }
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "code_review", "escalation_reason": ""}),
            )?;
            grant_both(self, tx, &workflow, &snapshot)?;
            require_ready(self, tx, &snapshot, &project)?;
            tx.update_workflow_review(workflow_review_id, &json!({"status": "reviewing"}))?;
            tx.update_action(
                uuid_of(&action, "action_id"),
                &json!({
                    "status": "pending",
                    "worker_id": Value::Null,
                    "lease_token": Value::Null,
                    "lease_expires_at": Value::Null,
                }),
            )?;
            let receipt = json!({
                "status": "peer_verdict_replay_queued",
                "workflow_id": workflow_id.to_string(),
                "workflow_review_id": workflow_review_id.to_string(),
                "source_task_id": text(&task, "id"),
                "reviewer_attempt_id": reviewer_attempt_id.to_string(),
                "reviewer_result_sha256": result_sha,
                "target_sha256": target_sha,
                "action_id": text(&action, "action_id"),
            });
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": self.config().owner,
                "project_alias": project,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {"status": "peer_verdict_replay_queued", "receipt": receipt},
            }))?;
            tx.notify_jobs()?;
            Ok(receipt)
        })
    }

    /// _recover_peer_verdicts.
    pub fn recover_peer_verdicts(&self) -> Result<(), WorkError> {
        let candidates = self.tx_factory().peer_verdict_candidates()?;
        for candidate in &candidates {
            let result = self.retry_peer_verdict(
                text(candidate, "project_alias"),
                uuid_of(candidate, "workflow_review_id"),
                int_of(candidate, "source_revision"),
                uuid_of(candidate, "attempt_id"),
                text(candidate, "result_sha256"),
                text(candidate, "target_sha256"),
                &format!("peer-wire-{}", text(candidate, "workflow_review_id")),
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
