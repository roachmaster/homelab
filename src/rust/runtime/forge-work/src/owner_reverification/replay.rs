use serde_json::{json, Value};

use crate::owner_control::is_int;
use crate::work_error::WorkError;
use crate::workflow::{text, uuid_of};
use crate::workflow_tx::WorkflowTx;

use super::contract::{source_key, POLICY, STATUS};
use super::support::{is_canonical_uuid, opt_uuid, reconcile_required};

/// replay: the exact-replay path for a completed v2 action.
/// The saved receipt must be the decision port's result
/// document (an optional operator actor aside), chained to
/// its control receipt.
pub fn replay(
    tx: &mut dyn WorkflowTx,
    task: &Value,
    action: &Value,
    request: &Value,
    digest: &str,
) -> Result<Value, WorkError> {
    let intent = &action["intent"];
    let finish = &action["finish_receipt"];
    if !intent.is_object() || !finish.is_object() || !intent["request"].is_object() {
        return Err(reconcile_required());
    }
    if intent["request"] != *request {
        return Err(WorkError::rejected(409, "idempotency_conflict"));
    }
    let saved = &finish["receipt"];
    if !saved.is_object() {
        return Err(reconcile_required());
    }
    let expected_revision = request["expected_revision"].as_i64().unwrap_or(-1);
    let mut keys: Vec<&str> = saved
        .as_object()
        .map(|map| map.keys().map(String::as_str).collect())
        .unwrap_or_default();
    keys.retain(|key| *key != "actor");
    keys.sort_unstable();
    let actor_ok = saved["actor"].is_null()
        || saved["actor"] == json!({"kind": "operator", "id": text(task, "owner_id")});
    let valid =
        keys == [
            "base_revision",
            "project_alias",
            "review_id",
            "revision",
            "status",
            "task_id",
        ] && actor_ok
            && saved["project_alias"] == task["project_alias"]
            && saved["task_id"].as_str() == Some(&uuid_of(task, "id").to_string())
            && is_int(&saved["base_revision"])
            && saved["base_revision"].as_i64() == Some(expected_revision)
            && is_int(&saved["revision"])
            && saved["revision"].as_i64() == Some(expected_revision + 1)
            && saved["status"].as_str() == Some("awaiting_review")
            && is_canonical_uuid(&saved["review_id"])
            && saved["review_id"] != request["review_id"];
    if !valid {
        return Err(reconcile_required());
    }
    let task_id = uuid_of(task, "id");
    let control = tx.control_receipt(
        text(task, "project_alias"),
        task_id,
        text(request, "idempotency_key"),
    )?;
    let control_ok = control
        .as_ref()
        .map(|control| {
            control["action"].as_str() == Some("review_decide")
                && control["intent_digest"].as_str() == Some(digest)
                && control["receipt_json"] == *saved
                && control["base_revision"].as_i64() == Some(expected_revision)
                && control["result_revision"].as_i64() == Some(expected_revision + 1)
        })
        .unwrap_or(false);
    let workflow_id = uuid_of(task, "workflow_id");
    if text(action, "status") != "completed"
        || action["owner_id"].as_str() != Some(tx.owner())
        || action["project_alias"] != task["project_alias"]
        || intent["policy"].as_str() != Some(POLICY)
        || intent["workflow_id"].as_str() != Some(&workflow_id.to_string())
        || text(action, "source_key")
            != source_key(
                workflow_id,
                opt_uuid(request, "review_id").unwrap_or_default(),
            )
        || finish["status"].as_str() != Some(STATUS)
        || !control_ok
    {
        return Err(reconcile_required());
    }
    Ok(saved.clone())
}
