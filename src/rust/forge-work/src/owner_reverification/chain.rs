use serde_json::{json, Value};
use uuid::Uuid;

use crate::execution_policy::sha256_canonical;
use crate::owner_control::{is_int, key_set, valid_key, verification_source_key};
use crate::work_error::WorkError;
use crate::workflow::{int_of, text, uuid_of};
use crate::workflow_tx::WorkflowTx;

use super::contract::{request_digest, source_key, POLICY, STATUS, V1};
use super::failure::failed_ci;
use super::support::{mismatch, opt_uuid, source_identity_of};

/// _review_chain: prove every revision between the real
/// published receipt and this review. Each link is one
/// decide action (v1 or v2 policy) whose receipt appended
/// exactly the next review, chained to its control receipt;
/// the walk must end at a v1 link rooted in the owner
/// continuation's review.
pub(super) fn review_chain(
    tx: &mut dyn WorkflowTx,
    task: &Value,
    workflow: &Value,
    latest: &Value,
    rec: &Value,
    owner: &Value,
) -> Result<Value, WorkError> {
    let workflow_id = uuid_of(workflow, "workflow_id");
    let floor = int_of(rec, "task_revision");
    let mut q = latest.clone();
    let mut seen: Vec<Uuid> = Vec::new();
    let mut chain: Vec<Value> = Vec::new();
    let mut v1 = false;
    while int_of(&q, "source_revision") != floor {
        let q_id = uuid_of(&q, "review_id");
        if seen.contains(&q_id) || chain.len() >= 32 || int_of(&q, "source_revision") < floor {
            return Err(mismatch());
        }
        seen.push(q_id);
        let previous_id = opt_uuid(&q, "previous_review_id").ok_or_else(mismatch)?;
        let previous = tx.review_row(previous_id, false)?.ok_or_else(mismatch)?;
        let actions = tx.receipt_review_actions(
            text(task, "project_alias"),
            workflow_id,
            &q_id.to_string(),
            &[V1.to_string(), POLICY.to_string()],
        )?;
        if actions.len() != 1
            || source_identity_of(&previous) != source_identity_of(&q)
            || int_of(&q, "source_revision") != int_of(&previous, "source_revision") + 1
            || int_of(&q, "infrastructure_retries")
                != int_of(&previous, "infrastructure_retries") + 1
        {
            return Err(mismatch());
        }
        if text(&previous, "phase") != "local"
            || text(&previous, "status") != "handoff"
            || text(&previous, "reason") != "no_progress"
        {
            return Err(mismatch());
        }
        failed_ci(&previous)?;
        let action = &actions[0];
        let intent = &action["intent"];
        let finish = &action["finish_receipt"];
        let request = &intent["request"];
        if !intent.is_object()
            || !finish.is_object()
            || !request.is_object()
            || !finish["receipt"].is_object()
        {
            return Err(mismatch());
        }
        let note = text(request, "note");
        if !key_set(
            request,
            &[
                "project_alias",
                "task_id",
                "expected_revision",
                "review_id",
                "decision",
                "agent_profile",
                "note",
                "idempotency_key",
                "findings",
                "verified_finding_ids",
            ],
        ) || !is_int(&request["expected_revision"])
            || !valid_key(text(request, "idempotency_key"))
            || note.trim().is_empty()
            || note.len() > 2048
        {
            return Err(mismatch());
        }
        let policy = text(intent, "policy");
        let expected_key = if policy == V1 {
            verification_source_key(workflow_id)
        } else {
            source_key(workflow_id, previous_id)
        };
        let mut expected = json!({
            "project_alias": task["project_alias"],
            "task_id": uuid_of(task, "id").to_string(),
            "base_revision": previous["source_revision"],
            "revision": q["source_revision"],
            "status": "awaiting_review",
            "review_id": q_id.to_string(),
        });
        // The Rust adapter returns the plain control receipt and attributes its event
        // separately. Historical receipts can also carry that same authenticated actor.
        if finish["receipt"].get("actor").is_some() {
            expected["actor"] = json!({"kind": "operator", "id": text(task, "owner_id")});
        }
        if text(action, "status") != "completed"
            || text(action, "source_key") != expected_key
            || finish["status"].as_str() != Some(STATUS)
            || finish["receipt"] != expected
            || intent["workflow_id"].as_str() != Some(&workflow_id.to_string())
            || request["project_alias"] != task["project_alias"]
            || request["task_id"].as_str() != Some(&uuid_of(task, "id").to_string())
            || request["review_id"].as_str() != Some(&previous_id.to_string())
            || request["expected_revision"] != previous["source_revision"]
            || request["decision"].as_str() != Some("retry_infrastructure")
            || request["agent_profile"] != workflow["snapshot"]["author_profile"]
            || request["findings"] != json!([])
            || request["verified_finding_ids"] != json!([])
            || intent["source_attempt_id"].as_str()
                != opt_uuid(&q, "attempt_id")
                    .map(|id| id.to_string())
                    .as_deref()
            || intent["source_result_sha256"] != q["parent_result_sha256"]
            || intent["source_workspace_digest"] != q["workspace_digest"]
            || intent["source_review_id"].as_str() != Some(&previous_id.to_string())
            || intent["verification_sha256"].as_str()
                != Some(&sha256_canonical(&previous["verification"]))
            || intent["infrastructure_retries"] != q["infrastructure_retries"]
            || intent["repair_rounds"] != previous["round"]
            || intent["stagnant_rounds"] != previous["stagnant_rounds"]
            || intent["plan_revisions"] != workflow["plan_revisions"]
            || intent["automatic_allowance_renewed"] != json!(false)
        {
            return Err(mismatch());
        }
        let control = tx.control_receipt(
            text(task, "project_alias"),
            uuid_of(task, "id"),
            text(request, "idempotency_key"),
        )?;
        let control_ok = control
            .as_ref()
            .map(|control| {
                control["action"].as_str() == Some("review_decide")
                    && control["intent_digest"].as_str() == Some(&request_digest(request))
                    && control["receipt_json"] == expected
                    && control["base_revision"] == previous["source_revision"]
                    && control["result_revision"] == q["source_revision"]
            })
            .unwrap_or(false);
        if !control_ok {
            return Err(mismatch());
        }
        v1 = v1 || policy == V1;
        chain.push(json!({
            "action_id": uuid_of(action, "action_id").to_string(),
            "policy": policy,
            "previous_review_id": previous_id.to_string(),
            "review_id": q_id.to_string(),
            "source_revision": q["source_revision"],
        }));
        q = previous;
    }
    if !v1
        || opt_uuid(&q, "previous_review_id")
            .map(|id| id.to_string())
            .as_deref()
            != owner["intent"]["review_id"].as_str()
        || int_of(&q, "source_revision")
            != owner["finish_receipt"]["receipt"]["revision"]
                .as_i64()
                .unwrap_or(0)
                + 2
    {
        return Err(mismatch());
    }
    Ok(Value::Array(chain))
}
