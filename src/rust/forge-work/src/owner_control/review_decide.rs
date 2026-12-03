use std::rc::Rc;

use serde_json::{json, Value};

use crate::decision_requests::{ReviewDecideRequest, ReviewDecision};
use crate::execution_policy::sha256_canonical;
use crate::pinned_recipe::PinnedRecipe;
use crate::retry_policy::{budget_compatible_repair_policy, effective_repair_policy};
use crate::reviewer_correction::{resume_intent_digest, ReviewerCorrectionProvider};
use crate::work_error::WorkError;
use crate::workflow::{
    bool_of, denied, int_of, operator_actor, ready_for_recipe, text, uuid_of, WorkflowStore,
    NATIVE_POLICY_DIGESTS,
};
use crate::workflow_ingress::{parse_ts, BoundPreparationRetryAuthority};

use super::helpers::*;
use super::*;

impl OwnerControlProvider {
    pub fn new(
        flow: Rc<WorkflowStore>,
        correction: Option<Rc<ReviewerCorrectionProvider>>,
    ) -> Self {
        Self { flow, correction }
    }

    /// review_decide: once-only OWNER verification, never
    /// automatic allowance renewal. The old failed candidate
    /// is evidence. A new pending review acquires the exact
    /// stopped native artifact and prepares it against
    /// current main. None when the decision is not
    /// retry_infrastructure, the task is not a workflow task,
    /// or no owner continuation exists.
    pub fn review_decide(&self, command: &ReviewDecideRequest) -> Result<Option<Value>, WorkError> {
        if command.decision != ReviewDecision::RetryInfrastructure {
            return Ok(None);
        }
        let flow = &self.flow;
        let project = command.project_alias.as_str();
        flow.require_project(project)?;
        if !(1..(1i64 << 53)).contains(&command.expected_revision)
            || !valid_key(&command.idempotency_key)
            || command.note.len() > 2048
        {
            return Err(invalid_request());
        }
        let outcome = flow.tx_factory().run(false, &mut |tx| {
            tx.project_lock(project)?;
            let task = tx
                .task_in_project(project, command.task_id, true)?
                .ok_or_else(|| WorkError::not_found("task"))?;
            if !bool_of(&task, "workflow_required") || task["workflow_id"].is_null() {
                return Ok(Value::Null);
            }
            let workflow_id = uuid_of(&task, "workflow_id");
            let Some(owner_action) =
                tx.action_by_source(workflow_id, "decide", &owner_source_key(workflow_id))?
            else {
                return Ok(Value::Null);
            };
            if command.note.trim().is_empty()
                || !command.findings.is_null() && command.findings != json!([])
                || !command.verified_finding_ids.is_empty()
            {
                return Err(invalid_request());
            }
            let request = review_request_doc(command);
            let digest = crate::owner_reverification::request_digest(&request);
            if let Some(recovered) = tx.action_by_source(
                workflow_id,
                "decide",
                &crate::owner_reverification::source_key(workflow_id, command.review_id),
            )? {
                return crate::owner_reverification::replay(
                    tx, &task, &recovered, &request, &digest,
                );
            }
            let key = verification_source_key(workflow_id);
            if let Some(prior) = tx.action_by_source(workflow_id, "decide", &key)? {
                let prior_intent = &prior["intent"];
                let prior_finish = &prior["finish_receipt"];
                if !prior_intent.is_object()
                    || !prior_intent["request"].is_object()
                    || !prior_finish.is_object()
                    || !prior_finish["receipt"].is_object()
                {
                    return Err(reconcile_required());
                }
                if prior_intent["request"]["review_id"].as_str()
                    != Some(&command.review_id.to_string())
                {
                    return crate::owner_reverification::recover(
                        flow,
                        tx,
                        &task,
                        &owner_action,
                        command,
                        &request,
                        &digest,
                    );
                }
                if prior_intent["request"] != request {
                    return Err(WorkError::rejected(409, "idempotency_conflict"));
                }
                let saved = prior_finish["receipt"].clone();
                let control =
                    tx.control_receipt(project, command.task_id, &command.idempotency_key)?;
                let control_ok = control
                    .as_ref()
                    .map(|control| {
                        control["action"].as_str() == Some("review_decide")
                            && control["intent_digest"].as_str() == Some(digest.as_str())
                            && control["receipt_json"] == saved
                            && control["base_revision"].as_i64() == Some(command.expected_revision)
                            && control["result_revision"].as_i64()
                                == Some(command.expected_revision + 1)
                    })
                    .unwrap_or(false);
                if text(&prior, "status") != "completed"
                    || prior["owner_id"].as_str() != Some(flow.config().owner.as_str())
                    || prior["project_alias"].as_str() != Some(project)
                    || prior_intent["policy"].as_str() != Some(OWNER_VERIFY_RETRY)
                    || prior_finish["status"].as_str() != Some("owner_verification_queued")
                    || !control_ok
                {
                    return Err(reconcile_required());
                }
                return Ok(saved);
            }
            if tx
                .control_receipt(project, command.task_id, &command.idempotency_key)?
                .is_some()
            {
                return Err(WorkError::rejected(409, "idempotency_conflict"));
            }
            // The v1 owner continuation must itself be intact.
            let owner_intent = &owner_action["intent"];
            let owner_finish = &owner_action["finish_receipt"];
            if !owner_intent.is_object() || !owner_finish.is_object() {
                return Err(not_reviewable());
            }
            let owner_request = &owner_intent["request"];
            let owner_receipt = &owner_finish["receipt"];
            if !key_set(
                owner_request,
                &[
                    "project_alias",
                    "task_id",
                    "expected_revision",
                    "agent_profile",
                    "reconciliation_receipt_id",
                    "note",
                    "idempotency_key",
                ],
            ) || !is_int(&owner_request["expected_revision"])
            {
                return Err(not_reviewable());
            }
            let owner_revision = owner_request["expected_revision"].as_i64().unwrap_or(-3);
            if owner_action["owner_id"].as_str() != Some(flow.config().owner.as_str())
                || owner_action["project_alias"].as_str() != Some(project)
                || text(&owner_action, "status") != "completed"
                || owner_intent["policy"].as_str() != Some(OWNER_CODE_RESUME)
                || owner_intent["workflow_id"].as_str() != Some(&workflow_id.to_string())
                || owner_request["task_id"].as_str() != Some(&command.task_id.to_string())
                || owner_request["project_alias"].as_str() != Some(project)
                || owner_finish["status"].as_str() != Some("owner_continued")
                || owner_receipt["status"].as_str() != Some("queued")
                || owner_receipt["revision"].as_i64() != Some(owner_revision + 1)
                || owner_receipt["task_id"].as_str() != Some(&command.task_id.to_string())
                || owner_receipt["project_alias"].as_str() != Some(project)
            {
                return Err(not_reviewable());
            }
            let owner_control = tx.control_receipt(
                project,
                command.task_id,
                text(owner_request, "idempotency_key"),
            )?;
            let owner_digest = resume_intent_digest(
                text(owner_request, "project_alias"),
                text(owner_request, "task_id"),
                int_of(owner_request, "expected_revision"),
                text(owner_request, "agent_profile"),
                text(owner_request, "reconciliation_receipt_id"),
                text(owner_request, "note"),
            );
            let owner_control_ok = owner_control
                .as_ref()
                .map(|control| {
                    control["action"].as_str() == Some("resume")
                        && control["receipt_json"] == *owner_receipt
                        && control["intent_digest"].as_str() == Some(owner_digest.as_str())
                })
                .unwrap_or(false);
            if !owner_control_ok {
                return Err(not_reviewable());
            }
            let w = tx.workflow(workflow_id, true)?.ok_or_else(not_reviewable)?;
            if bool_of(&w, "enabled")
                || text(&w, "phase") != "escalated"
                || text(&w, "escalation_reason") != "no_progress"
                || int_of(&task, "revision") != command.expected_revision
                || int_of(&task, "revision") != owner_receipt["revision"].as_i64().unwrap_or(0) + 2
                || text(&task, "status") != "awaiting_review"
                || text(&task, "mode") != "implement"
                || bool_of(&task, "auto_repair")
                || !task["workflow_review_id"].is_null()
                || !task["cancelled_at"].is_null()
            {
                return Err(not_reviewable());
            }
            flow.current_policy(tx, &w)?;
            let p = w["snapshot"].clone();
            let recipe = PinnedRecipe::from_snapshot(&p, "author_implement", flow.native())
                .map_err(WorkError::store)?;
            if command.agent_profile.as_deref() != Some(text(&p, "author_profile"))
                || task["agent_profile"] != p["author_profile"]
                || task["pinned_recipe"] != recipe.to_dict()
                || task["recipe_digest"].as_str() != Some(recipe.digest.as_str())
                || owner_intent["policy_digest"] != w["policy_digest"]
                || owner_intent["recipe_digest"].as_str() != Some(recipe.digest.as_str())
                || owner_intent["plan_revisions"] != w["plan_revisions"]
            {
                return Err(mismatch());
            }
            let q = tx
                .latest_review(project, command.task_id)?
                .ok_or_else(not_reviewable)?;
            let effective =
                effective_repair_policy(&p["repair_policy"], &flow.config().repair_policy)
                    .map_err(WorkError::store)?;
            if uuid_of(&q, "review_id") != command.review_id
                || text(&q, "phase") != "local"
                || text(&q, "status") != "handoff"
                || text(&q, "reason") != "no_progress"
                || opt_uuid(&q, "attempt_id") != opt_uuid(&task, "latest_attempt_id")
                || q["attempt_id"].as_str() == owner_intent["source_attempt_id"].as_str()
                || q["previous_review_id"].as_str() != owner_intent["review_id"].as_str()
                || int_of(&q, "source_revision") != int_of(&task, "revision")
                || q["base_revision"] != task["base_revision"]
                || q["plan_decision_id"] != task["plan_decision_id"]
                || q["scope_plan_decision_id"] != task["scope_plan_decision_id"]
                || q["candidate_commit"].is_null()
                || q["gate_manifest_sha256"].is_null()
                || !q["repair_task_id"].is_null()
                || int_of(&q, "infrastructure_retries")
                    >= effective["max_infrastructure_retries"]
                        .as_i64()
                        .unwrap_or(0)
            {
                return Err(not_reviewable());
            }
            let failure = verification_failure(&q)?;
            let attempt = tx
                .attempt(command.task_id, uuid_of(&task, "latest_attempt_id"))?
                .ok_or_else(reconcile_required)?;
            let rec = tx
                .receipt_by_id(command.task_id, uuid_of(&q, "reconciliation_receipt_id"))?
                .ok_or_else(reconcile_required)?;
            let proof = &rec["stop_proof"];
            let checked = proof["checked_at"].as_str().and_then(parse_ts);
            let started = attempt["started_at"].as_str().and_then(parse_ts);
            if text(&attempt, "phase") != "stopped"
                || bool_of(&attempt, "reservation_active")
                || !attempt["lease_expires_at"].is_null()
                || attempt["published_at"].is_null()
                || attempt["result_sha256"] != q["parent_result_sha256"]
                || started
                    .map(|start| {
                        start <= parse_ts(text(&owner_action, "created_at")).unwrap_or(i128::MIN)
                    })
                    .unwrap_or(true)
                || attempt["pinned_recipe"] != recipe.to_dict()
                || attempt["recipe_digest"].as_str() != Some(recipe.digest.as_str())
                || opt_uuid(&rec, "attempt_id") != opt_uuid(&task, "latest_attempt_id")
                || int_of(&rec, "task_revision") != int_of(&task, "revision")
                || rec["workspace_digest"] != q["workspace_digest"]
                || proof["source"].as_str() != Some("systemd")
                || rec["created_at"].as_str() < attempt["published_at"].as_str()
                || checked.is_none()
                || checked < started
                || proof["scope_stopped"] != json!(true)
                || proof["unit_name"] != attempt["unit_name"]
            {
                return Err(reconcile_required());
            }
            let artifact = tx.artifact(command.task_id, uuid_of(&attempt, "attempt_id"))?;
            if artifact["result_sha256"] != q["parent_result_sha256"] {
                return Err(mismatch());
            }
            if tx.owner_workflow_busy(workflow_id)? {
                return Err(reconcile_required());
            }
            let root = if task["repair_root_task_id"].is_null() {
                command.task_id
            } else {
                uuid_of(&task, "repair_root_task_id")
            };
            let budget = tx.budget(project, root)?.ok_or_else(mismatch)?;
            if !budget_compatible_repair_policy(&p["repair_policy"], &budget["policy"])
                || int_of(&budget, "repair_rounds") != int_of(owner_intent, "repair_rounds")
                || int_of(&q, "round") != int_of(&budget, "repair_rounds")
                || int_of(&q, "stagnant_rounds") != int_of(&budget, "stagnant_rounds")
                || int_of(&budget, "stagnant_rounds")
                    < owner_intent["stagnant_rounds"].as_i64().unwrap_or(0)
            {
                return Err(mismatch());
            }
            require_owner_capability(tx)?;
            let reviewer_enabled = flow
                .config()
                .profiles
                .iter()
                .find(|(alias, _)| alias == text(&p, "reviewer_profile"))
                .map(|(_, profile)| profile.execution_enabled)
                .unwrap_or(false);
            if !reviewer_enabled {
                return Err(denied());
            }
            tx.update_workflow(
                workflow_id,
                &json!({"enabled": true, "phase": "checks", "escalation_reason": ""}),
            )?;
            flow.grant(tx, &w, text(&p, "reviewer_profile"), "review")?;
            let digests: Vec<String> = NATIVE_POLICY_DIGESTS
                .iter()
                .map(|d| d.to_string())
                .collect();
            let ready = tx.readiness(Some(&digests))?;
            let reviewer_recipe = PinnedRecipe::from_snapshot(&p, "reviewer_review", flow.native())
                .map_err(WorkError::store)?;
            if !ready_for_recipe(
                &ready,
                project,
                text(&p, "reviewer_profile"),
                "review",
                &reviewer_recipe,
            ) {
                return Err(WorkError::rejected(503, "unavailable"));
            }
            let authority = BoundPreparationRetryAuthority {
                workflow_id,
                task_id: command.task_id,
                attempt_id: uuid_of(&task, "latest_attempt_id"),
                revision: int_of(&task, "revision"),
                review_id: uuid_of(&q, "review_id"),
            };
            let mut decide = command.clone();
            decide.actor = operator_actor(&flow.config().owner);
            let receipt = tx.transition(
                crate::workflow_transition::WorkflowTransition::ReviewPreparation {
                    request: &decide,
                    authority: &authority,
                },
            )?;
            // Only this new pending row changes: old failed
            // candidate, seed, build, findings and finish
            // receipt remain immutable evidence.
            let new_review_id = opt_uuid(&receipt, "review_id").ok_or_else(reconcile_required)?;
            if tx.clear_pending_review(new_review_id, uuid_of(&q, "review_id"))? != 1 {
                return Err(reconcile_required());
            }
            let deadline_recoveries = tx.deadline_retry_count(workflow_id)?;
            let verification_retries = tx.verification_retries_sum(workflow_id, new_review_id)?;
            let intent = json!({
                "policy": OWNER_VERIFY_RETRY,
                "request": request,
                "workflow_id": workflow_id.to_string(),
                "source_attempt_id": attempt["attempt_id"],
                "source_result_sha256": q["parent_result_sha256"],
                "source_review_id": q["review_id"],
                "source_workspace_digest": q["workspace_digest"],
                "verification_sha256": sha256_canonical(&q["verification"]),
                "delivery_failure": failure,
                "repair_rounds": budget["repair_rounds"],
                "stagnant_rounds": budget["stagnant_rounds"],
                "plan_revisions": w["plan_revisions"],
                "infrastructure_retries": int_of(&q, "infrastructure_retries") + 1,
                "authority": "explicit_owner_verification_only",
                "automatic_allowance_renewed": false,
                "prior_recovery_history": {
                    "native_deadline_recoveries": deadline_recoveries,
                    "verification_infrastructure_retries": verification_retries,
                },
            });
            tx.insert_action(&json!({
                "workflow_id": workflow_id.to_string(),
                "owner_id": flow.config().owner,
                "project_alias": project,
                "kind": "decide",
                "source_key": key,
                "status": "completed",
                "intent": intent,
                "finish_receipt": {"status": "owner_verification_queued", "receipt": receipt},
            }))?;
            Ok(receipt)
        })?;
        Ok(if outcome.is_null() {
            None
        } else {
            Some(outcome)
        })
    }
}
