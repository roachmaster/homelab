//! Verify an immutable author delegation before replaying its outcome.

use super::{opt_uuid, reconcile_required, HANDOFF_POLICY, HANDOFF_PREFIX};
use crate::execution_policy::{sha256_canonical, MODEL_ROUTE_POLICY, MODEL_ROUTE_PREFIX};
use crate::operator_dtos::{AuthorHandoff, MAX_REVISION};
use crate::pinned_recipe::PinnedRecipe;
use crate::work_error::WorkError;
use crate::workflow_policy::intact;
use crate::workflow_tx::WorkflowTx;
use serde_json::Value;

/// Validate the immutable handoff evidence before selecting a future author or
/// returning the historical receipt for a duplicate request.
pub(super) fn completed_handoff<'a>(
    row: &'a Value,
    workflow: &Value,
    owner: &str,
    source: &Value,
    expected: &Value,
) -> Result<&'a Value, WorkError> {
    let intent = &row["intent"];
    let finish = &row["finish_receipt"];
    let receipt = &finish["receipt"];
    let valid = (|| -> Option<bool> {
        let source_mode = intent["source_mode"].as_str()?;
        let entry = format!("author_{source_mode}");
        let task_id = opt_uuid(intent, "task_id")?;
        let revision = intent["source_revision"].as_i64()?;
        let target_digest = expected["recipes"][&entry]["digest"].as_str()?;
        Some(
            (1..MAX_REVISION).contains(&revision)
                && intent["policy"].as_str()? == HANDOFF_POLICY
                && intent["owner"].as_str()? == owner
                && intent["project_alias"].as_str()? == workflow["project_alias"].as_str()?
                && intent["workflow_id"].as_str()? == workflow["workflow_id"].as_str()?
                && intent["original_snapshot_sha256"].as_str()?
                    == workflow["policy_digest"].as_str()?
                && intent["source_snapshot"] == *source
                && intent["source_snapshot_sha256"].as_str()?
                    == source["policy_digest"].as_str()?
                && intent["source_profile"].as_str()? == source["author_profile"].as_str()?
                && matches!(
                    intent["source_status"].as_str()?,
                    "queued" | "quota_blocked"
                )
                && matches!(source_mode, "plan" | "implement")
                && intent["source_recipe_digest"].as_str()?
                    == source["recipes"][&entry]["digest"].as_str()?
                && intent["target_profile"].as_str()? == expected["author_profile"].as_str()?
                && intent["effective_snapshot"] == *expected
                && row["source_key"].as_str()? == format!("{HANDOFF_PREFIX}{task_id}")
                && finish["status"].as_str()? == "provider_author_handed_off"
                && finish["intent_sha256"].as_str()? == sha256_canonical(intent)
                && receipt["task_id"] == intent["task_id"]
                && receipt["revision"].as_i64()? == revision + 1
                && receipt["base_revision"].as_i64()? == revision
                && receipt["project_alias"] == intent["project_alias"]
                && receipt["recipe_digest"].as_str()? == target_digest
                && receipt["status"].as_str()? == "queued",
        )
    })();
    if valid != Some(true) {
        return Err(reconcile_required());
    }
    Ok(receipt)
}

/// Replay uses the original project policy and durable model-route record, so a
/// later deployment can change its configured author without changing history.
pub(super) fn replay_handoff(
    tx: &mut dyn WorkflowTx,
    row: &Value,
    workflow: &Value,
    owner: &str,
    command: &AuthorHandoff,
) -> Result<Value, WorkError> {
    let intent = &row["intent"];
    let source = &intent["source_snapshot"];
    let target = &intent["effective_snapshot"];
    if row["status"] != "completed"
        || intent["task_id"] != command.task_id.to_string()
        || intent["source_revision"].as_i64() != Some(command.expected_revision)
        || intent.get("source_attempt_id")
            != Some(&serde_json::json!(command
                .source_attempt_id
                .map(|id| id.to_string())))
        || opt_uuid(intent, "quota_source_attempt_id") != Some(command.quota_source_attempt_id)
        || !intact(&workflow["snapshot"])
        || workflow["snapshot"]["policy_digest"] != workflow["policy_digest"]
        || !intact(source)
        || !intact(target)
        || !immutable_overlay(source, target)
    {
        return Err(reconcile_required());
    }
    if source != &workflow["snapshot"] {
        let workflow_id = opt_uuid(workflow, "workflow_id").ok_or_else(reconcile_required)?;
        let rows = tx.model_route_actions(&command.project_alias, workflow_id)?;
        let [route] = rows.as_slice() else {
            return Err(reconcile_required());
        };
        let origin = &route["intent"];
        let finish = &route["finish_receipt"];
        let attempt = opt_uuid(origin, "source_attempt_id").ok_or_else(reconcile_required)?;
        if origin["policy"] != MODEL_ROUTE_POLICY
            || origin["owner"] != owner
            || origin["project_alias"] != command.project_alias
            || origin["workflow_id"] != workflow["workflow_id"]
            || origin["original_snapshot_sha256"] != workflow["policy_digest"]
            || origin["effective_snapshot"] != *source
            || !frozen_model_route(&workflow["snapshot"], source, &origin["model"])
            || intent["source_model"] != origin["model"]
            || route["source_key"] != format!("{MODEL_ROUTE_PREFIX}{attempt}")
            || finish["status"] != "provider_model_routed"
            || finish["intent_sha256"] != sha256_canonical(origin)
            || finish["receipt"]["task_id"] != origin["task_id"]
            || finish["receipt"]["status"] != "queued"
        {
            return Err(reconcile_required());
        }
    }
    completed_handoff(row, workflow, owner, source, target).cloned()
}

/// A persisted model route can replace only the model in each frozen author recipe.
fn frozen_model_route(frozen: &Value, source: &Value, model: &Value) -> bool {
    if !model.as_str().is_some_and(|name| !name.is_empty()) {
        return false;
    }
    let mut routed = frozen.clone();
    for entry in ["author_plan", "author_implement"] {
        let recipe = &mut routed["recipes"][entry]["recipe"];
        if recipe["backend"] != "antigravity" {
            return false;
        }
        recipe["model"] = model.clone();
        let digest = sha256_canonical(recipe);
        routed["recipes"][entry]["digest"] = digest.into();
    }
    routed["policy_digest"] = source["policy_digest"].clone();
    routed == *source
}

/// Author delegation changes only its two recipes, author alias, and policy digest.
fn immutable_overlay(source: &Value, target: &Value) -> bool {
    let Some(alias) = target["author_profile"].as_str() else {
        return false;
    };
    if alias.is_empty() || source["author_profile"] == alias || source["reviewer_profile"] == alias
    {
        return false;
    }
    let mut rebuilt = source.clone();
    rebuilt["author_profile"] = target["author_profile"].clone();
    for (entry, mode) in [("author_plan", "plan"), ("author_implement", "implement")] {
        let selected = &target["recipes"][entry];
        let Ok(recipe) = PinnedRecipe::from_entry(selected, &|_, _, _| true) else {
            return false;
        };
        if recipe.version != 2
            || recipe.to_dict() != selected["recipe"]
            || !recipe
                .resource_profile
                .strip_prefix("forge-coding-v")
                .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            || !crate::validation::is_digest(&selected["recipe"]["policy_digest"])
            || source["recipes"][entry]["recipe"]["backend"] != "antigravity"
            || selected["recipe"]["backend"] != "codex"
            || selected["recipe"]["mode"] != mode
            || selected["digest"] != sha256_canonical(&selected["recipe"])
        {
            return false;
        }
        rebuilt["recipes"][entry] = selected.clone();
    }
    rebuilt["policy_digest"] = target["policy_digest"].clone();
    rebuilt == *target
}
