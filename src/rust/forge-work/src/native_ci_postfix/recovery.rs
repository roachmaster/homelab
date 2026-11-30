use serde_json::{json, Value};
use uuid::Uuid;

use super::*;
use crate::execution_policy::sha256_canonical;
use crate::retry_policy::effective_repair_policy;
use crate::work_error::WorkError;
use crate::workflow::{bool_of, int_of, present, text, uuid_of, WorkflowStore};
use crate::workflow_ingress::BoundPreparationRetryAuthority;
use crate::workflow_tx::BusyCheck;

/// NativeCiPostfixRecovery: appends the one exact stopped-
/// source review under the bound post-fix authority.
pub struct NativeCiPostfixRecovery {
    proof: Box<dyn PostfixProofPort>,
    ledger: Box<dyn PostfixLedgerPort>,
}

impl NativeCiPostfixRecovery {
    pub fn new(proof: Box<dyn PostfixProofPort>, ledger: Box<dyn PostfixLedgerPort>) -> Self {
        Self { proof, ledger }
    }

    pub fn recover(
        &self,
        flow: &WorkflowStore,
        command: &NativeCiPostfix,
    ) -> Result<Value, WorkError> {
        flow.require_project(&command.project_alias)?;
        let request = command.request();
        let intent_digest = sha256_canonical(&request);
        // The ledger lock is held across the transaction and
        // released only after it commits (Python's ExitStack
        // wraps the flow transaction).
        let mut lock_slot: Option<Box<dyn PostfixEventLock>> = None;
        let result = flow.tx_factory().run(false, &mut |tx| {
            tx.project_lock(&command.project_alias)?;
            let task = tx
                .task_in_project(&command.project_alias, command.task_id, true)?
                .ok_or_else(|| WorkError::not_found("task"))?;
            let workflow_id = uuid_of(&task, "workflow_id");
            if let Some(prior) = tx.action_by_source(workflow_id, "decide", POSTFIX_POLICY)? {
                if prior["intent"]["request"] != request
                    || text(&prior["intent"], "intent_digest") != intent_digest
                {
                    return Err(rejected(409, "idempotency_conflict"));
                }
                if text(&prior, "status") != "completed"
                    || text(&prior["finish_receipt"], "status") != "postfix_verification_queued"
                {
                    return Err(reconcile_required());
                }
                return Ok(prior["finish_receipt"]["receipt"].clone());
            }
            let workflow = tx.workflow(workflow_id, true)?;
            let workflow =
                workflow_gate(workflow, &task, command.expected_revision, POSTFIX_REASON)?;
            let (snapshot, author) = author_recipe(flow, tx, &workflow, &task)?;
            let q = tx
                .latest_review(&command.project_alias, command.task_id)?
                .ok_or_else(not_reviewable)?;
            let v = &q["verification"];
            let finish = &q["finish_receipt"];
            let out = &finish["outcome"];
            let checks_ok = v["checks"].as_array().is_some_and(|checks| {
                checks.len() == 45
                    && checks.iter().all(|check| {
                        text(check, "status") == "not_run"
                            && check["head_sha"] == q["candidate_commit"]
                    })
            });
            if uuid_of(&q, "review_id") != command.review_id
                || text(&q, "status") != "handoff"
                || text(&q, "phase") != "local"
                || text(&q, "reason") != POSTFIX_REASON
                || int_of(&q, "source_revision") != int_of(&task, "revision")
                || uuid_of(&q, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || int_of(&q, "infrastructure_retries") != 20
                || q["base_revision"] != task["base_revision"]
                || q["plan_decision_id"] != task["plan_decision_id"]
                || q["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || uuid_of(&q, "reconciliation_receipt_id") != command.reconciliation_receipt_id
                || !present(&q, "finish_token")
                || !present(&q, "candidate_commit")
                || !present(&q, "gate_manifest_sha256")
                || present(&q, "repair_task_id")
                || !v.is_object()
                || !finish.is_object()
                || v["checks_passed"].as_bool() != Some(false)
                || v["cleanup_confirmed"].as_bool() != Some(true)
                || !checks_ok
                || text(finish, "status") != "handoff"
                || text(finish, "review_id") != uuid_of(&q, "review_id").to_string()
                || text(out, "disposition") != "handoff"
                || text(out, "reason") != POSTFIX_REASON
                || out["verification"] != *v
                || out["candidate_commit"] != q["candidate_commit"]
                || out["gate_manifest_sha256"] != q["gate_manifest_sha256"]
            {
                return Err(not_reviewable());
            }
            if !flow.retry_events_enabled() {
                return Err(rejected(503, "unavailable"));
            }
            let locked = self.ledger.acquire(
                flow.config().owner.as_str(),
                &command.project_alias,
                workflow_id,
                uuid_of(&q, "review_id"),
                command.event_id,
            )?;
            let event = tx.get(command.event_id)?;
            if event.is_null()
                || text(&event, "kind") != "infrastructure"
                || text(&event, "status") != "exhausted"
                || int_of(&event, "used") != 20
                || int_of(&event, "limit") != 20
            {
                return Err(rejected(409, "retry_exhausted"));
            }
            let attempt = tx
                .attempt(command.task_id, uuid_of(&task, "latest_attempt_id"))?
                .ok_or_else(reconcile_required)?;
            let rec = tx
                .receipt_by_id(command.task_id, command.reconciliation_receipt_id)?
                .ok_or_else(reconcile_required)?;
            if uuid_of(&rec, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || int_of(&rec, "task_revision") != int_of(&task, "revision")
                || rec["workspace_digest"] != q["workspace_digest"]
                || uuid_of(&attempt, "workflow_id") != workflow_id
                || attempt["plan_decision_id"] != task["plan_decision_id"]
                || attempt["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || text(&attempt, "phase") != "stopped"
                || bool_of(&attempt, "reservation_active")
                || present(&attempt, "lease_expires_at")
                || !present(&attempt, "published_at")
                || attempt["result_sha256"] != q["parent_result_sha256"]
                || text(&attempt, "recipe_digest") != author.digest
                || attempt["pinned_recipe"] != author.to_dict()
                || !stop_proof_ok(&rec, &attempt)
            {
                return Err(reconcile_required());
            }
            let plan_task_id = if present(&task, "plan_decision_id") {
                command.task_id
            } else {
                uuid_of(&workflow, "root_task_id")
            };
            let plan_id = if present(&task, "plan_decision_id") {
                uuid_of(&task, "plan_decision_id")
            } else {
                uuid_of(&task, "scope_plan_decision_id")
            };
            let plan = tx.plan_decision(plan_id)?.ok_or_else(mismatch)?;
            if text(&plan, "decision") != "resume" || uuid_of(&plan, "task_id") != plan_task_id {
                return Err(mismatch());
            }
            let plan_artifact =
                tx.artifact(uuid_of(&plan, "task_id"), uuid_of(&plan, "plan_attempt_id"))?;
            if plan_artifact["result_sha256"] != plan["plan_sha256"] {
                return Err(mismatch());
            }
            let source_artifact =
                tx.artifact(command.task_id, uuid_of(&task, "latest_attempt_id"))?;
            if source_artifact["result_sha256"] != q["parent_result_sha256"] {
                return Err(mismatch());
            }
            let workflow_tasks: Vec<Uuid> = tx
                .tasks_of_workflow(workflow_id)?
                .iter()
                .map(|row| uuid_of(row, "id"))
                .collect();
            if tx.cancel_receipt_exists(&command.project_alias, &workflow_tasks)? {
                return Err(not_reviewable());
            }
            if tx.workflow_busy(workflow_id, BusyCheck::NativeCiRecovery)? {
                return Err(reconcile_required());
            }
            let proof = self.proof.acquire(command, &task, &q, &workflow)?;
            if proof.review_id != uuid_of(&q, "review_id")
                || proof.candidate_commit != text(&q, "candidate_commit")
                || proof.deployed_fix_revision != command.deployed_fix_revision
                || proof.new_helper_sha256 != command.new_helper_sha256
                || locked.event_id() != command.event_id
                || proof.event_digest != locked.source_digest()
            {
                return Err(mismatch());
            }
            lock_slot = Some(locked);
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "checks", "escalation_reason": ""}),
            )?;
            grant_and_ready(
                flow,
                tx,
                &workflow,
                &snapshot,
                &command.project_alias,
                ("reviewer_profile", "review", "reviewer_review"),
            )?;
            let authority = BoundPostfixVerificationAuthority::admit(
                BoundPreparationRetryAuthority {
                    workflow_id,
                    task_id: command.task_id,
                    attempt_id: uuid_of(&attempt, "attempt_id"),
                    revision: int_of(&task, "revision"),
                    review_id: uuid_of(&q, "review_id"),
                },
                flow.config().owner.clone(),
                command.project_alias.clone(),
                20,
                text(&q, "candidate_commit").to_string(),
                text(&q, "gate_manifest_sha256").to_string(),
                sha256_canonical(v),
                source_identity_of(&q),
            );
            let mut receipt = tx.transition(
                crate::workflow_transition::WorkflowTransition::ReviewPostfix {
                    request: &decide_request(
                        &command.project_alias,
                        &task,
                        uuid_of(&q, "review_id"),
                        &command.note,
                        &command.idempotency_key,
                        &flow.config().owner,
                    ),
                    authority: &authority,
                },
            )?;
            let new_review_id = uuid_of(&receipt, "review_id");
            clear_review_fields(tx, new_review_id)?;
            let new = tx.review_row(new_review_id, false)?.ok_or_else(mismatch)?;
            if uuid_of(&new, "previous_review_id") != uuid_of(&q, "review_id")
                || text(&new, "status") != "pending"
                || int_of(&new, "infrastructure_retries") != 21
                || int_of(&new, "source_revision") != command.expected_revision + 1
                || source_identity_of(&new) != source_identity_of(&q)
                || present(&new, "candidate_commit")
                || present(&new, "gate_manifest_sha256")
                || new["verification"] != json!({})
                || present(&new, "owner_decision")
            {
                return Err(mismatch());
            }
            if let Some(object) = receipt.as_object_mut() {
                object.insert(
                    "infrastructure_event_id".to_string(),
                    json!(command.event_id.to_string()),
                );
                object.insert("automatic_attempts_used".to_string(), json!(20));
                object.insert("manual_verification_exception".to_string(), json!(true));
                object.insert("automatic_allowance_renewed".to_string(), json!(false));
                object.insert("verification_pending".to_string(), json!(true));
                object.insert("approval_granted".to_string(), json!(false));
            }
            let intent = json!({
                "policy": POSTFIX_POLICY,
                "request": request,
                "intent_digest": intent_digest,
                "proof": proof.proof,
                "event_digest": proof.event_digest,
                "source_attempt_id": uuid_of(&attempt, "attempt_id").to_string(),
                "source_result_sha256": q["parent_result_sha256"],
                "approved_plan_id": uuid_of(&plan, "decision_id").to_string(),
            });
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": flow.config().owner,
                "project_alias": command.project_alias,
                "kind": "decide",
                "source_key": POSTFIX_POLICY,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {
                    "status": "postfix_verification_queued",
                    "receipt": receipt.clone(),
                },
            }))?;
            tx.notify_jobs()?;
            Ok(receipt)
        });
        drop(lock_slot);
        result
    }
}

/// NativeCiReprepareRecovery: re-queues verification for a
/// stopped native CI context change under the existing
/// budgets (the plain preparation authority).
pub struct NativeCiReprepareRecovery {
    proof: Box<dyn ReprepareProofPort>,
}

impl NativeCiReprepareRecovery {
    pub fn new(proof: Box<dyn ReprepareProofPort>) -> Self {
        Self { proof }
    }

    pub fn recover(
        &self,
        flow: &WorkflowStore,
        command: &NativeCiReprepare,
    ) -> Result<Value, WorkError> {
        flow.require_project(&command.project_alias)?;
        let request = command.request();
        let key = format!("{REPREPARE_POLICY}:{}", command.review_id);
        let intent_sha = sha256_canonical(&request);
        flow.tx_factory().run(false, &mut |tx| {
            tx.project_lock(&command.project_alias)?;
            let task = tx
                .task_in_project(&command.project_alias, command.task_id, true)?
                .ok_or_else(|| WorkError::not_found("task"))?;
            let workflow_id = uuid_of(&task, "workflow_id");
            if let Some(prior) = tx.action_by_source(workflow_id, "decide", &key)? {
                if prior["intent"]["request"] != request
                    || text(&prior["intent"], "intent_sha256") != intent_sha
                {
                    return Err(rejected(409, "idempotency_conflict"));
                }
                if text(&prior, "status") != "completed"
                    || text(&prior["finish_receipt"], "status") != "native_ci_reprepare_queued"
                {
                    return Err(reconcile_required());
                }
                return Ok(prior["finish_receipt"]["receipt"].clone());
            }
            let workflow = tx.workflow(workflow_id, true)?;
            let workflow =
                workflow_gate(workflow, &task, command.expected_revision, REPREPARE_REASON)?;
            let (snapshot, author) = author_recipe(flow, tx, &workflow, &task)?;
            if !present(&task, "plan_decision_id") && !present(&task, "scope_plan_decision_id") {
                return Err(mismatch());
            }
            let effective =
                effective_repair_policy(&snapshot["repair_policy"], &flow.config().repair_policy)
                    .map_err(WorkError::store)?;
            let repair_limit = effective["max_infrastructure_retries"]
                .as_i64()
                .unwrap_or(0);
            let q = tx
                .latest_review(&command.project_alias, command.task_id)?
                .ok_or_else(not_reviewable)?;
            let v = &q["verification"];
            let finish = &q["finish_receipt"];
            let out = &finish["outcome"];
            if uuid_of(&q, "review_id") != command.review_id
                || text(&q, "status") != "handoff"
                || text(&q, "phase") != "local"
                || text(&q, "reason") != REPREPARE_REASON
                || int_of(&q, "source_revision") != int_of(&task, "revision")
                || uuid_of(&q, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || q["base_revision"] != task["base_revision"]
                || q["plan_decision_id"] != task["plan_decision_id"]
                || q["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || uuid_of(&q, "reconciliation_receipt_id") != command.reconciliation_receipt_id
                || !present(&q, "candidate_commit")
                || !present(&q, "gate_manifest_sha256")
                || !present(&q, "finish_token")
                || int_of(&q, "infrastructure_retries") >= repair_limit
                || !v.is_object()
                || !finish.is_object()
                || v["checks_passed"].as_bool() != Some(false)
                || v["checks"] != json!([])
                || v["cleanup_confirmed"].as_bool() != Some(true)
                || text(v, "failure_stage") != "checks"
                || text(v, "exception_type") != "PublicationError"
                || text(finish, "status") != "handoff"
                || text(finish, "review_id") != uuid_of(&q, "review_id").to_string()
                || text(out, "disposition") != "handoff"
                || text(out, "reason") != REPREPARE_REASON
                || out["verification"] != *v
                || out["candidate_commit"] != q["candidate_commit"]
                || out["gate_manifest_sha256"] != q["gate_manifest_sha256"]
            {
                return Err(not_reviewable());
            }
            let attempt = tx
                .attempt(command.task_id, uuid_of(&task, "latest_attempt_id"))?
                .ok_or_else(reconcile_required)?;
            let rec = tx
                .receipt_by_id(command.task_id, command.reconciliation_receipt_id)?
                .ok_or_else(reconcile_required)?;
            if uuid_of(&rec, "attempt_id") != uuid_of(&task, "latest_attempt_id")
                || int_of(&rec, "task_revision") != int_of(&task, "revision")
                || rec["workspace_digest"] != q["workspace_digest"]
                || uuid_of(&attempt, "workflow_id") != workflow_id
                || attempt["plan_decision_id"] != task["plan_decision_id"]
                || attempt["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || text(&attempt, "phase") != "stopped"
                || bool_of(&attempt, "reservation_active")
                || present(&attempt, "lease_expires_at")
                || !present(&attempt, "published_at")
                || attempt["result_sha256"] != q["parent_result_sha256"]
                || text(&attempt, "recipe_digest") != author.digest
                || !stop_proof_ok(&rec, &attempt)
            {
                return Err(reconcile_required());
            }
            let plan_task_id = if present(&task, "plan_decision_id") {
                command.task_id
            } else {
                uuid_of(&workflow, "root_task_id")
            };
            let plan_id = if present(&task, "plan_decision_id") {
                uuid_of(&task, "plan_decision_id")
            } else {
                uuid_of(&task, "scope_plan_decision_id")
            };
            let plan = tx.plan_decision(plan_id)?.ok_or_else(mismatch)?;
            if text(&plan, "decision") != "resume" || uuid_of(&plan, "task_id") != plan_task_id {
                return Err(mismatch());
            }
            // The source artifact must exist and verify (the
            // Python flow fetches it and discards the value).
            let _artifact = tx.artifact(command.task_id, uuid_of(&task, "latest_attempt_id"))?;
            let root_task_id = uuid_of(&workflow, "root_task_id");
            if tx.cancel_receipt_exists(&command.project_alias, &[command.task_id, root_task_id])? {
                return Err(not_reviewable());
            }
            if tx.workflow_busy(workflow_id, BusyCheck::NativeCiRecovery)? {
                return Err(reconcile_required());
            }
            let proof = self.proof.acquire(&task, &q, &workflow)?;
            if proof["process_started"].as_bool() != Some(false) {
                return Err(reconcile_required());
            }
            if !flow.retry_events_enabled() {
                return Err(rejected(503, "unavailable"));
            }
            let scope = flow.retry_scope(&workflow)?;
            let phase = format!(
                "infrastructure.native-ci-context.{}",
                uuid_of(&task, "latest_attempt_id")
            );
            let digest = sha256_canonical(&json!({
                "finish_receipt": q["finish_receipt"].clone(),
                "proof": proof.clone(),
            }));
            let event = tx.observe_failure(
                &scope,
                "infrastructure",
                &format!("review:{}", uuid_of(&q, "review_id")),
                &digest,
                &[],
                &phase,
                &[],
            )?;
            let event = tx.reserve(uuid_of(&event, "event_id"), &key)?;
            if text(&event, "status") == "exhausted" {
                return Err(rejected(409, "retry_exhausted"));
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "checks", "escalation_reason": ""}),
            )?;
            grant_and_ready(
                flow,
                tx,
                &workflow,
                &snapshot,
                &command.project_alias,
                ("author_profile", "implement", "author_implement"),
            )?;
            grant_and_ready(
                flow,
                tx,
                &workflow,
                &snapshot,
                &command.project_alias,
                ("reviewer_profile", "review", "reviewer_review"),
            )?;
            let authority = BoundPreparationRetryAuthority {
                workflow_id,
                task_id: command.task_id,
                attempt_id: uuid_of(&task, "latest_attempt_id"),
                revision: int_of(&task, "revision"),
                review_id: uuid_of(&q, "review_id"),
            };
            let result = tx.transition(
                crate::workflow_transition::WorkflowTransition::ReviewPreparation {
                    request: &decide_request(
                        &command.project_alias,
                        &task,
                        uuid_of(&q, "review_id"),
                        &command.note,
                        &command.idempotency_key,
                        &flow.config().owner,
                    ),
                    authority: &authority,
                },
            )?;
            let new_review_id = uuid_of(&result, "review_id");
            clear_review_fields(tx, new_review_id)?;
            let new = tx.review_row(new_review_id, false)?.ok_or_else(mismatch)?;
            let identity_fields = [
                "owner_id",
                "project_alias",
                "task_id",
                "attempt_id",
                "reconciliation_receipt_id",
                "workspace_digest",
                "parent_result_sha256",
                "plan_decision_id",
                "scope_plan_decision_id",
            ];
            if new_review_id == uuid_of(&q, "review_id")
                || uuid_of(&new, "previous_review_id") != uuid_of(&q, "review_id")
                || text(&new, "status") != "pending"
                || int_of(&new, "source_revision") != command.expected_revision + 1
                || identity_fields.iter().any(|field| new[*field] != q[*field])
                || present(&new, "candidate_commit")
                || present(&new, "gate_manifest_sha256")
                || new["verification"] != json!({})
                || present(&new, "owner_decision")
            {
                return Err(mismatch());
            }
            let registration = json!({
                "source_review_id": uuid_of(&q, "review_id").to_string(),
                "review_id": new_review_id.to_string(),
                "source_attempt_id": uuid_of(&task, "latest_attempt_id").to_string(),
                "source_sha256": q["parent_result_sha256"],
                "workspace_digest": q["workspace_digest"],
                "proof": proof.clone(),
                "verification_pending": true,
                "approval_granted": false,
            });
            let resolved = tx.resolve_verified(
                &scope,
                "infrastructure",
                &format!("ci-registration:{new_review_id}"),
                &sha256_canonical(&registration),
                Some(&phase),
            )?;
            if uuid_of(&resolved, "event_id") != uuid_of(&event, "event_id")
                || text(&resolved, "status") != "resolved"
            {
                return Err(mismatch());
            }
            let mut receipt = result;
            if let Some(object) = receipt.as_object_mut() {
                object.insert(
                    "infrastructure_event_id".to_string(),
                    event["event_id"].clone(),
                );
                object.insert("infrastructure_used".to_string(), event["used"].clone());
                object.insert("infrastructure_status".to_string(), json!("resolved"));
                object.insert(
                    "source_attempt_id".to_string(),
                    json!(uuid_of(&task, "latest_attempt_id").to_string()),
                );
                object.insert("verification_pending".to_string(), json!(true));
                object.insert("approval_granted".to_string(), json!(false));
            }
            let intent = json!({
                "policy": REPREPARE_POLICY,
                "request": request,
                "intent_sha256": intent_sha,
                "proof": proof,
            });
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": flow.config().owner,
                "project_alias": command.project_alias,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {
                    "status": "native_ci_reprepare_queued",
                    "receipt": receipt.clone(),
                },
            }))?;
            tx.notify_jobs()?;
            Ok(receipt)
        })
    }
}
