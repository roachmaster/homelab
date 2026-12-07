use serde_json::{json, Value};

use crate::decision_requests::ReviewDecideRequest;
use crate::execution_policy::sha256_canonical;
use crate::owner_control::{
    is_int, key_set, require_owner_capability, valid_key, OWNER_CODE_RESUME,
};
use crate::pinned_recipe::PinnedRecipe;
use crate::retry_policy::{budget_compatible_repair_policy, effective_repair_policy};
use crate::reviewer_correction::resume_intent_digest;
use crate::work_error::WorkError;
use crate::workflow::{
    bool_of, denied, int_of, operator_actor, ready_for_recipe, text, uuid_of, WorkflowStore,
    NATIVE_POLICY_DIGESTS,
};
use crate::workflow_ingress::{parse_ts, BoundPreparationRetryAuthority};
use crate::workflow_tx::WorkflowTx;

use super::authority::BoundOwnerVerificationAuthority;
use super::chain::review_chain;
use super::contract::{source_key, POLICY, STATUS};
use super::failure::failed_ci;
use super::support::{
    mismatch, not_reviewable, opt_uuid, reconcile_required, source_identity_of,
};

/// recover: the v2 fresh path, inside the caller's locked
/// owner transaction. Proves the owner continuation, the
/// failed review's chain back to it, and the stopped
/// attempt; then appends one new pending review through
/// the decision port under the bound owner authority and
/// records the v2 decide action.
#[allow(clippy::too_many_arguments)]
pub fn recover(
    flow: &WorkflowStore,
    tx: &mut dyn WorkflowTx,
    task: &Value,
    owner: &Value,
    command: &ReviewDecideRequest,
    request: &Value,
    _digest: &str,
) -> Result<Value, WorkError> {
    let project = command.project_alias.as_str();
    let task_id = command.task_id;
    if tx
        .control_receipt(project, task_id, &command.idempotency_key)?
        .is_some()
    {
        return Err(WorkError::rejected(409, "idempotency_conflict"));
    }
    let workflow_id = uuid_of(task, "workflow_id");
    let w = tx.workflow(workflow_id, true)?.ok_or_else(not_reviewable)?;
    if bool_of(&w, "enabled")
        || text(&w, "phase") != "escalated"
        || text(&w, "escalation_reason") != "no_progress"
        || int_of(task, "revision") != command.expected_revision
        || text(task, "status") != "awaiting_review"
        || text(task, "mode") != "implement"
        || !task["workflow_review_id"].is_null()
        || bool_of(task, "auto_repair")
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
    {
        return Err(mismatch());
    }
    // The v1 owner continuation must itself be intact.
    let oi = &owner["intent"];
    let of = &owner["finish_receipt"];
    let ore = &oi["request"];
    if !oi.is_object()
        || !of.is_object()
        || !ore.is_object()
        || !of["receipt"].is_object()
        || !key_set(
            ore,
            &[
                "project_alias",
                "task_id",
                "expected_revision",
                "agent_profile",
                "reconciliation_receipt_id",
                "note",
                "idempotency_key",
            ],
        )
        || !valid_key(text(ore, "idempotency_key"))
        || ["repair_rounds", "stagnant_rounds", "plan_revisions"]
            .iter()
            .any(|key| !is_int(&oi[*key]) || oi[*key].as_i64().unwrap_or(-1) < 0)
    {
        return Err(mismatch());
    }
    let owner_digest = resume_intent_digest(
        text(ore, "project_alias"),
        text(ore, "task_id"),
        int_of(ore, "expected_revision"),
        text(ore, "agent_profile"),
        text(ore, "reconciliation_receipt_id"),
        text(ore, "note"),
    );
    let valid_owner = text(owner, "status") == "completed"
        && owner["owner_id"].as_str() == Some(flow.config().owner.as_str())
        && owner["project_alias"] == task["project_alias"]
        && oi["policy"].as_str() == Some(OWNER_CODE_RESUME)
        && oi["workflow_id"].as_str() == Some(&workflow_id.to_string())
        && oi["policy_digest"] == w["policy_digest"]
        && oi["recipe_digest"].as_str() == Some(recipe.digest.as_str())
        && oi["plan_revisions"] == w["plan_revisions"]
        && ore["task_id"].as_str() == Some(&task_id.to_string())
        && ore["project_alias"] == task["project_alias"]
        && ore["agent_profile"] == p["author_profile"]
        && of["status"].as_str() == Some("owner_continued")
        && of["receipt"]["status"].as_str() == Some("queued")
        && of["receipt"]["task_id"].as_str() == Some(&task_id.to_string())
        && of["receipt"]["project_alias"] == task["project_alias"]
        && is_int(&ore["expected_revision"])
        && of["receipt"]["base_revision"] == ore["expected_revision"]
        && of["receipt"]["revision"].as_i64() == Some(int_of(ore, "expected_revision") + 1)
        && of["receipt"]["recipe_digest"].as_str() == Some(recipe.digest.as_str());
    if !valid_owner {
        return Err(not_reviewable());
    }
    let control = tx.control_receipt(project, task_id, text(ore, "idempotency_key"))?;
    let control_ok = control
        .as_ref()
        .map(|control| {
            control["action"].as_str() == Some("resume")
                && control["intent_digest"].as_str() == Some(owner_digest.as_str())
                && control["receipt_json"] == of["receipt"]
                && control["base_revision"] == ore["expected_revision"]
                && control["result_revision"] == of["receipt"]["revision"]
        })
        .unwrap_or(false);
    if !control_ok {
        return Err(mismatch());
    }
    let q = tx
        .latest_review(project, task_id)?
        .ok_or_else(not_reviewable)?;
    if uuid_of(&q, "review_id") != command.review_id
        || text(&q, "phase") != "local"
        || text(&q, "status") != "handoff"
        || text(&q, "reason") != "no_progress"
        || int_of(&q, "source_revision") != int_of(task, "revision")
        || opt_uuid(&q, "attempt_id") != opt_uuid(task, "latest_attempt_id")
        || q["base_revision"] != task["base_revision"]
        || q["plan_decision_id"] != task["plan_decision_id"]
        || q["scope_plan_decision_id"] != task["scope_plan_decision_id"]
        || !q["repair_task_id"].is_null()
        || q["candidate_commit"]
            .as_str()
            .map(str::is_empty)
            .unwrap_or(true)
        || q["gate_manifest_sha256"]
            .as_str()
            .map(str::is_empty)
            .unwrap_or(true)
        || !(0..32).contains(&int_of(&q, "infrastructure_retries"))
    {
        return Err(not_reviewable());
    }
    let failure = failed_ci(&q)?;
    let attempt = tx.attempt(task_id, uuid_of(task, "latest_attempt_id"))?;
    let rec = tx.receipt_by_id(task_id, uuid_of(&q, "reconciliation_receipt_id"))?;
    let (Some(attempt), Some(rec)) = (attempt, rec) else {
        return Err(reconcile_required());
    };
    let proof = &rec["stop_proof"];
    let checked = proof["checked_at"].as_str().and_then(parse_ts);
    let started = attempt["started_at"].as_str().and_then(parse_ts);
    let owner_created = owner["created_at"].as_str().and_then(parse_ts);
    if text(&attempt, "phase") != "stopped"
        || bool_of(&attempt, "reservation_active")
        || !attempt["lease_expires_at"].is_null()
        || text(&attempt, "outcome") != "awaiting_review"
        || attempt["published_at"].is_null()
        || attempt["result_sha256"] != q["parent_result_sha256"]
        || started
            .map(|start| start <= owner_created.unwrap_or(i128::MAX))
            .unwrap_or(true)
        || attempt["pinned_recipe"] != recipe.to_dict()
        || attempt["recipe_digest"].as_str() != Some(recipe.digest.as_str())
        || opt_uuid(&rec, "attempt_id") != opt_uuid(task, "latest_attempt_id")
        || rec["workspace_digest"] != q["workspace_digest"]
        || rec["created_at"].as_str() < attempt["published_at"].as_str()
        || checked.is_none()
        || checked < started
        || proof["scope_stopped"] != json!(true)
        || proof["source"].as_str() != Some("systemd")
        || proof["unit_name"] != attempt["unit_name"]
    {
        return Err(reconcile_required());
    }
    let chain = review_chain(tx, task, &w, &q, &rec, owner)?;
    let artifact = tx.artifact(task_id, uuid_of(&attempt, "attempt_id"))?;
    if artifact["result_sha256"] != q["parent_result_sha256"] {
        return Err(mismatch());
    }
    let plan_id = opt_uuid(&q, "plan_decision_id")
        .or_else(|| opt_uuid(&q, "scope_plan_decision_id"))
        .ok_or_else(mismatch)?;
    let plan = tx.plan_decision(plan_id)?.ok_or_else(mismatch)?;
    if text(&plan, "decision") != "resume"
        || uuid_of(&plan, "decision_id").to_string() != text(oi, "plan_decision_id")
        || plan["plan_sha256"].as_str() != Some(text(oi, "plan_sha256"))
    {
        return Err(mismatch());
    }
    let plan_artifact =
        tx.artifact(uuid_of(&plan, "task_id"), uuid_of(&plan, "plan_attempt_id"))?;
    if plan_artifact["result_sha256"] != plan["plan_sha256"] {
        return Err(mismatch());
    }
    if tx.owner_workflow_busy(workflow_id)? {
        return Err(reconcile_required());
    }
    let root = if task["repair_root_task_id"].is_null() {
        task_id
    } else {
        uuid_of(task, "repair_root_task_id")
    };
    let budget = tx.budget(project, root)?.ok_or_else(mismatch)?;
    if !budget_compatible_repair_policy(&p["repair_policy"], &budget["policy"])
        || budget["repair_rounds"] != oi["repair_rounds"]
        || int_of(&q, "round") != int_of(&budget, "repair_rounds")
        || int_of(&q, "stagnant_rounds") != int_of(&budget, "stagnant_rounds")
        || int_of(&budget, "stagnant_rounds") < oi["stagnant_rounds"].as_i64().unwrap_or(0)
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
    let authority = BoundOwnerVerificationAuthority::admit(
        BoundPreparationRetryAuthority {
            workflow_id,
            task_id,
            attempt_id: uuid_of(task, "latest_attempt_id"),
            revision: int_of(task, "revision"),
            review_id: uuid_of(&q, "review_id"),
        },
        flow.config().owner.clone(),
        project.to_string(),
        int_of(&q, "infrastructure_retries"),
        text(&q, "candidate_commit").to_string(),
        text(&q, "gate_manifest_sha256").to_string(),
        sha256_canonical(&q["verification"]),
        source_identity_of(&q),
    );
    let mut decide = command.clone();
    decide.actor = operator_actor(&flow.config().owner);
    let receipt = tx.transition(
        crate::workflow_transition::WorkflowTransition::ReviewOwner {
            request: &decide,
            authority: &authority,
        },
    )?;
    let new_review_id = opt_uuid(&receipt, "review_id").ok_or_else(reconcile_required)?;
    if tx.clear_pending_review(new_review_id, uuid_of(&q, "review_id"))? != 1 {
        return Err(reconcile_required());
    }
    let deadline_recoveries = tx.deadline_retry_count(workflow_id)?;
    let verification_retries = tx.verification_retries_sum(workflow_id, new_review_id)?;
    let effective = effective_repair_policy(&p["repair_policy"], &flow.config().repair_policy)
        .map_err(WorkError::store)?;
    let intent = json!({
        "policy": POLICY,
        "request": request,
        "workflow_id": workflow_id.to_string(),
        "policy_digest": w["policy_digest"],
        "source_attempt_id": opt_uuid(&q, "attempt_id").map(|id| id.to_string()),
        "source_result_sha256": q["parent_result_sha256"],
        "source_review_id": uuid_of(&q, "review_id").to_string(),
        "source_workspace_digest": q["workspace_digest"],
        "candidate_commit": q["candidate_commit"],
        "gate_manifest_sha256": q["gate_manifest_sha256"],
        "verification_sha256": sha256_canonical(&q["verification"]),
        "delivery_failure": failure,
        "source_lineage": chain,
        "reconciliation_receipt_id": uuid_of(&rec, "receipt_id").to_string(),
        "published_revision": rec["task_revision"],
        "repair_rounds": budget["repair_rounds"],
        "stagnant_rounds": budget["stagnant_rounds"],
        "plan_revisions": w["plan_revisions"],
        "infrastructure_retries": int_of(&q, "infrastructure_retries") + 1,
        "previous_infrastructure_retries": q["infrastructure_retries"],
        "automatic_max_infrastructure_retries": effective["max_infrastructure_retries"],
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
        "source_key": source_key(workflow_id, uuid_of(&q, "review_id")),
        "status": "completed",
        "intent": intent,
        "finish_receipt": {"status": STATUS, "receipt": receipt},
    }))?;
    Ok(receipt)
}
