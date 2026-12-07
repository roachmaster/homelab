use crate::workflow_transition::WorkflowTransition;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::execution_policy::sha256_canonical;
use crate::pinned_recipe::PinnedRecipe;
use crate::validation::is_canonical_uuid;
use crate::work_error::WorkError;
use crate::work_requests::ResumeRequest;
use crate::workflow::{
    coordinator_actor, int_of, native_deadline_phase, present, text, uuid_of, WorkflowStore,
    NATIVE_DEADLINE_EVENT_POLICY, NATIVE_DEADLINE_NOTE, NATIVE_DEADLINE_POLICY,
    NATIVE_DEADLINE_RETRIES, NATIVE_POLICY_DIGESTS,
};
use crate::workflow_tx::WorkflowTx;

use super::*;

impl WorkflowStore {
    /// _native_deadline_event: retain the legacy stopped-action
    /// ledger in the selected retry port. Late ingestion
    /// reserves only an already completed, control-receipt-bound
    /// action; it never queues its writer again.
    fn native_deadline_event(
        &self,
        tx: &mut dyn WorkflowTx,
        workflow: &Value,
        task: &Value,
        attempt: &Value,
        receipt_row: &Value,
    ) -> Result<Value, WorkError> {
        let scope = self.retry_scope(workflow)?;
        let phase = native_deadline_phase(uuid_of(task, "id"));
        let plan_decision = if present(task, "plan_decision_id") {
            text(task, "plan_decision_id").to_string()
        } else {
            text(task, "scope_plan_decision_id").to_string()
        };
        let proof = json!({
            "attempt_id": text(attempt, "attempt_id"),
            "reconciliation_receipt_id": text(receipt_row, "receipt_id"),
            "workspace_digest": receipt_row["workspace_digest"],
            "plan_decision_id": plan_decision,
            "recipe_digest": task["recipe_digest"],
        });
        let event = tx.observe_failure(
            &scope,
            "infrastructure",
            text(attempt, "attempt_id"),
            &sha256_canonical(&proof),
            &[],
            &phase,
            &[],
        )?;
        let legacy = tx.legacy_deadline_actions(
            uuid_of(workflow, "workflow_id"),
            text(task, "project_alias"),
            uuid_of(task, "id"),
            text(attempt, "started_at"),
        )?;
        if legacy.len() as i64 > NATIVE_DEADLINE_RETRIES {
            return Err(reconcile_required());
        }
        for action in &legacy {
            let intent = &action["intent"];
            let finish = &action["finish_receipt"];
            if !intent.is_object() || !finish.is_object() {
                return Err(reconcile_required());
            }
            for field in ["source_attempt_id", "reconciliation_receipt_id"] {
                let value = intent[field].as_str().unwrap_or_default();
                if !is_canonical_uuid(&json!(value)) {
                    return Err(reconcile_required());
                }
            }
            if intent["source_revision"]
                .as_i64()
                .map(|v| v < 1)
                .unwrap_or(true)
                || intent["max_native_deadline_retries"].as_i64() != Some(NATIVE_DEADLINE_RETRIES)
                || text(action, "source_key")
                    != format!(
                        "native-deadline-retry:{}",
                        text(intent, "source_attempt_id")
                    )
                || text(finish, "status") != "native_deadline_retried"
                || !finish["receipt"].is_object()
            {
                return Err(reconcile_required());
            }
            let retained = tx
                .retained_resume_receipt(
                    uuid_of(task, "id"),
                    uuid_of(intent, "reconciliation_receipt_id"),
                    text(intent, "idempotency_key"),
                )?
                .ok_or_else(reconcile_required)?;
            if text(&retained, "attempt_id") != text(intent, "source_attempt_id")
                || retained["task_revision"] != intent["source_revision"]
                || retained["workspace_digest"] != intent["workspace_digest"]
                || retained["receipt_json"] != finish["receipt"]
                || finish["receipt"]["task_id"].as_str() != Some(text(task, "id"))
                || finish["receipt"]["status"].as_str() != Some("queued")
            {
                return Err(reconcile_required());
            }
            let observed = tx.observe_failure(
                &scope,
                "infrastructure",
                &format!("native-deadline-legacy:{}", text(action, "action_id")),
                &sha256_canonical(&json!({"intent": intent, "finish": finish})),
                &[],
                &phase,
                &[],
            )?;
            if observed["event_id"] != event["event_id"]
                && observed["status"].as_str() != Some("resolved")
            {
                return Err(reconcile_required());
            }
            tx.reserve(uuid_of(&observed, "event_id"), text(action, "source_key"))?;
        }
        tx.get(uuid_of(&event, "event_id"))
    }

    /// retry_native_timeout: supported private operator /
    /// automatic ingress; never a browser override. The retry
    /// port accounts up to twenty recoveries in the same
    /// unresolved deadline event; configurations without it
    /// retain the one-shot allowance.
    pub fn retry_native_timeout(
        &self,
        project_alias: &str,
        task_id: Uuid,
        expected_revision: i64,
        reconciliation_receipt_id: Uuid,
        idempotency_key: &str,
        note: &str,
    ) -> Result<Value, WorkError> {
        self.require_project(project_alias)?;
        if expected_revision < 1 || !valid_key(idempotency_key) || note.len() > 1024 {
            return Err(invalid());
        }
        let project = project_alias.to_string();
        let key_note = note.to_string();
        let idem = idempotency_key.to_string();
        self.tx_factory().run(false, &mut |tx| {
            tx.project_lock(&project)?;
            let task = tx
                .task_in_project(&project, task_id, true)?
                .ok_or_else(|| WorkError::rejected(404, "not_found"))?;
            let receipt_row = tx
                .receipt_by_id(task_id, reconciliation_receipt_id)?
                .ok_or_else(reconcile_required)?;
            let key = format!("native-deadline-retry:{}", text(&receipt_row, "attempt_id"));
            let mut intent = json!({
                "policy": NATIVE_DEADLINE_POLICY,
                "max_native_deadline_retries": NATIVE_DEADLINE_RETRIES,
                "task_id": task_id.to_string(),
                "source_attempt_id": text(&receipt_row, "attempt_id"),
                "source_revision": expected_revision,
                "reconciliation_receipt_id": reconciliation_receipt_id.to_string(),
                "workspace_digest": receipt_row["workspace_digest"],
                "idempotency_key": idem,
                "note": key_note,
            });
            let mut event_intent = intent.clone();
            event_intent["policy"] = json!(NATIVE_DEADLINE_EVENT_POLICY);
            event_intent["max_native_deadline_retries"] = json!(crate::retry_policy::AGENT_RETRY_LIMIT);
            event_intent["phase_id"] = json!(native_deadline_phase(task_id));
            let workflow_id = uuid_of(&task, "workflow_id");
            if let Some(previous) = tx.action_by_source(workflow_id, "decide", &key)? {
                if previous["intent"] != intent && previous["intent"] != event_intent {
                    return Err(WorkError::rejected(409, "idempotency_conflict"));
                }
                if text(&previous, "status") != "completed"
                    || !previous["finish_receipt"].is_object()
                {
                    return Err(reconcile_required());
                }
                return Ok(previous["finish_receipt"]["receipt"].clone());
            }
            if int_of(&task, "revision") != expected_revision {
                return Err(WorkError::rejected(409, "revision_conflict"));
            }
            if tx.owner_continuation_used(workflow_id)? {
                return Err(not_reviewable());
            }
            let workflow = workflow_in_project(self, tx, workflow_id, &project, true)?;
            let workflow = match workflow {
                Some(workflow) => {
                    let phase = text(&workflow, "phase");
                    let enabled = workflow["enabled"].as_bool().unwrap_or(false);
                    if !matches!(phase, "implement" | "repair" | "escalated")
                        || (phase != "escalated" && !enabled)
                        || (phase == "escalated"
                            && !matches!(
                                text(&workflow, "escalation_reason"),
                                "Agent stopped: needs_reconcile" | "Agent stopped: failed"
                            ))
                    {
                        return Err(not_reviewable());
                    }
                    workflow
                }
                None => return Err(not_reviewable()),
            };
            let snapshot = self.snapshot_of(&workflow)?;
            self.current_policy(tx, &workflow)?;
            let recipe = PinnedRecipe::from_snapshot(&snapshot, "author_implement", self.native())
                .map_err(WorkError::store)?;
            if task["workflow_required"].as_bool() != Some(true)
                || present(&task, "workflow_review_id")
                || text(&task, "mode") != "implement"
                || !matches!(text(&task, "status"), "needs_reconcile" | "failed")
                || present(&task, "cancelled_at")
                || uuid_of(&task, "latest_attempt_id") != uuid_of(&receipt_row, "attempt_id")
                || int_of(&receipt_row, "task_revision") != int_of(&task, "revision")
                || (!present(&task, "plan_decision_id") && !present(&task, "scope_plan_decision_id"))
                || text(&task, "agent_profile") != text(&snapshot, "author_profile")
                || text(&task, "recipe_digest") != recipe.digest
                || task["pinned_recipe"] != recipe.to_dict()
            {
                return Err(not_reviewable());
            }
            let attempt = tx.attempt(task_id, uuid_of(&receipt_row, "attempt_id"))?;
            let proof = &receipt_row["stop_proof"];
            let attempt = match attempt {
                Some(attempt) => attempt,
                None => return Err(reconcile_required()),
            };
            let checked_ok = match (
                proof["checked_at"].as_str().and_then(parse_ts),
                parse_ts(text(&attempt, "deadline_at")),
            ) {
                (Some(checked), Some(deadline)) => checked >= deadline,
                _ => false,
            };
            if text(&attempt, "phase") != "stopped"
                || attempt["reservation_active"].as_bool() != Some(false)
                || present(&attempt, "lease_expires_at")
                || present(&attempt, "result_sha256")
                || !present(&attempt, "finished_at")
                || !ts_ge(text(&attempt, "finished_at"), text(&attempt, "deadline_at"))
                || !ts_ge(text(&receipt_row, "created_at"), text(&attempt, "deadline_at"))
                || !checked_ok
                || attempt["pinned_recipe"] != recipe.to_dict()
                || text(&attempt, "recipe_digest") != recipe.digest
                || proof["scope_stopped"].as_bool() != Some(true)
                || text(proof, "source") != "systemd"
                || text(proof, "unit_name") != text(&attempt, "unit_name")
            {
                return Err(reconcile_required());
            }
            if !tx.deadline_witnessed(
                task_id,
                uuid_of(&attempt, "attempt_id"),
                text(&attempt, "deadline_at"),
            )? {
                return Err(not_reviewable());
            }
            if tx.blocked_event(task_id, text(&attempt, "started_at"))? {
                return Err(not_reviewable());
            }
            if tx.writer_active(workflow_id)? {
                return Err(reconcile_required());
            }
            if tx.workflow_busy(workflow_id, crate::workflow_tx::BusyCheck::Preparation)? {
                return Err(reconcile_required());
            }
            if tx.sibling_failure(workflow_id, task_id)? {
                return Err(not_reviewable());
            }
            let prior_deadlines = tx.count_actions_by_source_prefix(
                workflow_id,
                Some("decide"),
                "native-deadline-retry:",
            )?;
            if !self.retry_events_enabled() && prior_deadlines >= NATIVE_DEADLINE_RETRIES {
                return Err(not_reviewable());
            }
            let mut event: Option<Value> = None;
            if self.retry_events_enabled() {
                let found = self.native_deadline_event(tx, &workflow, &task, &attempt, &receipt_row)?;
                if int_of(&found, "used") >= int_of(&found, "limit") {
                    let reserved = tx.reserve(uuid_of(&found, "event_id"), &key)?;
                    self.escalate(
                        tx,
                        &workflow,
                        "Native execution deadline event exhausted its twenty retry attempts. The stopped workspace and approved Plan are retained.",
                        None,
                    )?;
                    return Ok(json!({
                        "status": "needs_attention",
                        "reason": "native_deadline_event_exhausted",
                        "workflow_id": workflow_id.to_string(),
                        "retry_event": reserved,
                    }));
                }
                event = Some(found);
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "implement", "escalation_reason": ""}),
            )?;
            grant_both(self, tx, &workflow, &snapshot)?;
            require_ready(self, tx, &snapshot, &project)?;
            let authority = BoundNativeRetryAuthority {
                workflow_id,
                task_id,
                attempt_id: uuid_of(&receipt_row, "attempt_id"),
                revision: int_of(&task, "revision"),
            };
            authority.validate(&task, "native_timeout")?;
            let mut resume_note = NATIVE_DEADLINE_NOTE.to_string();
            if !key_note.is_empty() {
                resume_note.push_str("\nOperator context: ");
                resume_note.push_str(&key_note);
            }
            if let Some(found) = &event {
                let reserved = tx.reserve(uuid_of(found, "event_id"), &key)?;
                if text(&reserved, "status") == "exhausted" {
                    return Err(not_reviewable());
                }
                intent = event_intent;
                event = Some(reserved);
            }
            let receipt = tx.transition(WorkflowTransition::ResumeNativeRetry{request:&ResumeRequest {
                project_alias: project.clone(),
                task_id,
                expected_revision,
                idempotency_key: idem.clone(),
                agent_profile: text(&snapshot, "author_profile").to_string(),
                reconciliation_receipt_id,
                note: resume_note,
                allowed_modes: vec!["implement".to_string()],
                recipe_digest: recipe.digest.clone(),
                actor: coordinator_actor(),
            },recipe: &recipe, authority:&authority})?;
            let mut finish = json!({"status": "native_deadline_retried", "receipt": receipt});
            if let Some(event) = &event {
                finish["retry_event"] = event.clone();
            }
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": self.config().owner,
                "project_alias": project,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": finish,
            }))?;
            Ok(receipt)
        })
    }

    /// _recover_native_timeouts: the durable-event scan
    /// retries only reconciled deadline stops.
    pub fn recover_native_timeouts(&self) -> Result<(), WorkError> {
        let digests: Vec<String> = NATIVE_POLICY_DIGESTS
            .iter()
            .map(|d| d.to_string())
            .collect();
        let candidates = self
            .tx_factory()
            .native_timeout_candidates(self.retry_events_enabled(), &digests)?;
        for candidate in &candidates {
            let attempt_id = text(candidate, "attempt_id");
            let result = self.retry_native_timeout(
                text(candidate, "project_alias"),
                uuid_of(candidate, "id"),
                int_of(candidate, "revision"),
                uuid_of(candidate, "receipt_id"),
                &format!("native-deadline-{attempt_id}"),
                "",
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
