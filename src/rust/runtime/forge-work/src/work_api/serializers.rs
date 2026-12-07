use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::operator_dtos::MAX_REVISION;
use crate::work_error::WorkError;
use crate::work_types::{ControlOutcome, EventView, TaskSummary};

use super::decode_body::is_hex;
use super::*;

pub(super) fn respond_resume(
    correlation: &str,
    command: &WorkResume,
    outcome: &ControlOutcome,
) -> Result<(u16, Value), WorkError> {
    Ok((
        202,
        envelope(
            "work_resumed",
            correlation,
            receipt_dict(outcome, command.expected_revision, true)?,
        ),
    ))
}

pub(super) fn respond_plan(
    correlation: &str,
    command: &WorkPlanDecide,
    outcome: &ControlOutcome,
) -> Result<(u16, Value), WorkError> {
    {
        let status = if command.decision == "cancel" {
            200
        } else {
            202
        };
        let mut fields = receipt_dict(outcome, command.expected_revision, false)?
            .as_object()
            .cloned()
            .unwrap_or_default();
        let mode = if let Some(receipt) = &outcome.recorded_receipt {
            let mode = receipt["mode"]
                .as_str()
                .filter(|mode| matches!(*mode, "plan" | "implement" | "review"))
                .ok_or_else(unavailable)?;
            json!(mode)
        } else {
            json!(outcome.task.mode)
        };
        fields.insert("mode".to_string(), mode);
        Ok((
            status,
            envelope("work_plan_decided", correlation, Value::Object(fields)),
        ))
    }
}

pub(super) fn respond_review(
    correlation: &str,
    command: &WorkReviewDecide,
    outcome: &ControlOutcome,
) -> Result<(u16, Value), WorkError> {
    Ok((
        202,
        envelope("work_review_decided", correlation, {
            let mut value = receipt_with_extras(
                outcome,
                command.expected_revision,
                &["review_id", "repair_task_id"],
            )?;
            if value.get("review_id").is_none() && outcome.recorded_receipt.is_none() {
                value["review_id"] = json!(command.review_id.to_string());
            }
            if value["review_id"].as_str().is_none() {
                return Err(unavailable());
            }
            value
        }),
    ))
}

pub(super) fn respond_repair(
    correlation: &str,
    command: &WorkRepair,
    outcome: &ControlOutcome,
) -> Result<(u16, Value), WorkError> {
    Ok((
        202,
        envelope(
            "work_repair_submitted",
            correlation,
            receipt_with_extras(
                outcome,
                command.expected_revision,
                &["repair_task_id", "review_id"],
            )?,
        ),
    ))
}

pub(super) fn submitted_response(
    correlation: &str,
    outcome: &ControlOutcome,
) -> Result<(u16, Value), WorkError> {
    let task = &outcome.task;
    let receipt = if let Some(receipt) = &outcome.recorded_receipt {
        recorded_receipt(receipt, (&task.project_alias, task.task_id), None, true)?
    } else {
        json!({"task_id":task.task_id.to_string(),"project_alias":task.project_alias,"revision":task.revision,"status":task.status,"recipe_digest":task.recipe_digest})
    };
    Ok((202, envelope("work_submitted", correlation, receipt)))
}

pub(super) fn list_summary_dict(summary: &TaskSummary) -> Value {
    let mut value = summary_dict(summary);
    // Every normal list query carries this nullable column, unlike detail.
    value["workflow_phase"] = summary
        .workflow_phase
        .as_ref()
        .map(|phase| json!(phase))
        .unwrap_or(Value::Null);
    for (key, field) in [
        ("updated_at", summary.updated_at.as_ref().map(|v| json!(v))),
        (
            "workflow_enabled",
            summary.workflow_enabled.map(|v| json!(v)),
        ),
        ("delivery", summary.delivery.clone()),
        ("retry_event", summary.retry_event.clone()),
    ] {
        if let Some(field) = field {
            value[key] = field;
        }
    }
    value
}

pub(super) fn summary_dict(summary: &TaskSummary) -> Value {
    let mut map = Map::new();
    map.insert("task_id".to_string(), json!(summary.task_id.to_string()));
    map.insert(
        "correlation_id".to_string(),
        json!(summary.correlation_id.to_string()),
    );
    map.insert("project_alias".to_string(), json!(summary.project_alias));
    map.insert("base_revision".to_string(), json!(summary.base_revision));
    map.insert("mode".to_string(), json!(summary.mode));
    map.insert("agent_profile".to_string(), json!(summary.agent_profile));
    map.insert("recipe_digest".to_string(), json!(summary.recipe_digest));
    map.insert("status".to_string(), json!(summary.status));
    map.insert("revision".to_string(), json!(summary.revision));
    map.insert("created_at".to_string(), json!(summary.created_at));
    map.insert("task_kind".to_string(), json!(summary.task_kind));
    map.insert("defect".to_string(), json!(summary.defect));
    map.insert("filed_defects".to_string(), json!(summary.filed_defects));
    if let Some(title) = &summary.title {
        map.insert("title".to_string(), json!(title));
    }
    if let Some(required) = summary.workflow_required {
        map.insert("workflow_required".to_string(), json!(required));
    }
    if let Some(phase) = &summary.workflow_phase {
        map.insert("workflow_phase".to_string(), json!(phase));
    }
    Value::Object(map)
}

pub(super) fn event_dict(event: &EventView) -> Value {
    let mut map = Map::new();
    map.insert("sequence".to_string(), json!(event.sequence));
    map.insert("kind".to_string(), json!(event.kind.as_str()));
    map.insert("event_id".into(), json!(event.event_id.to_string()));
    map.insert(
        "correlation_id".into(),
        json!(event.correlation_id.to_string()),
    );
    if let Some(fields) = event.public.as_object() {
        for (key, value) in fields {
            map.insert(key.clone(), value.clone());
        }
    }
    map.insert("created_at".to_string(), json!(event.created_at));
    Value::Object(map)
}

/// The common decision-receipt projection: Python's receipts name
/// the caller's expected revision "base_revision".
pub(super) fn recorded_receipt(
    receipt: &Value,
    identity: (&str, Uuid),
    expected: Option<i64>,
    with_recipe: bool,
) -> Result<Value, WorkError> {
    let valid = receipt["project_alias"].as_str() == Some(identity.0)
        && receipt["task_id"].as_str() == Some(identity.1.to_string().as_str())
        && receipt["revision"]
            .as_i64()
            .is_some_and(|n| (1..=MAX_REVISION).contains(&n))
        && receipt["status"].as_str().is_some_and(|status| {
            matches!(
                status,
                "queued"
                    | "running"
                    | "cancel_requested"
                    | "awaiting_review"
                    | "completed"
                    | "failed"
                    | "cancelled"
                    | "needs_reconcile"
                    | "quota_blocked"
                    | "blocked_auth"
                    | "blocked_permission"
            )
        })
        && expected.is_none_or(|expected| receipt["base_revision"].as_i64() == Some(expected))
        && (!with_recipe
            || receipt["recipe_digest"]
                .as_str()
                .is_some_and(|digest| is_hex(digest, 64)));
    if !valid {
        return Err(unavailable());
    }
    let mut keys = vec!["project_alias", "task_id", "revision", "status"];
    if expected.is_some() {
        keys.push("base_revision");
    }
    if with_recipe {
        keys.push("recipe_digest");
    }
    Ok(restrict_receipt(receipt, &keys))
}

pub(super) fn append_receipt_extras(
    result: &mut Value,
    receipt: &Value,
    extras: &[&str],
) -> Result<(), WorkError> {
    for key in extras {
        if let Some(value) = receipt.get(*key) {
            if !value.is_null()
                && !value
                    .as_str()
                    .is_some_and(|s| Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s))
            {
                return Err(unavailable());
            }
            result[*key] = value.clone();
        }
    }
    Ok(())
}

pub(super) fn receipt_with_extras(
    outcome: &ControlOutcome,
    expected: i64,
    extras: &[&str],
) -> Result<Value, WorkError> {
    let mut result = receipt_dict(outcome, expected, false)?;
    if let Some(receipt) = &outcome.recorded_receipt {
        append_receipt_extras(&mut result, receipt, extras)?;
    }
    Ok(result)
}

pub(super) fn receipt_dict(
    outcome: &ControlOutcome,
    expected_revision: i64,
    with_recipe: bool,
) -> Result<Value, WorkError> {
    if let Some(receipt) = &outcome.recorded_receipt {
        return recorded_receipt(
            receipt,
            (&outcome.task.project_alias, outcome.task.task_id),
            Some(expected_revision),
            with_recipe,
        );
    }
    let task = &outcome.task;
    let mut map = Map::new();
    map.insert("project_alias".to_string(), json!(task.project_alias));
    map.insert("task_id".to_string(), json!(task.task_id.to_string()));
    map.insert("base_revision".to_string(), json!(expected_revision));
    map.insert("revision".to_string(), json!(task.revision));
    map.insert("status".to_string(), json!(task.status));
    if with_recipe {
        map.insert("recipe_digest".to_string(), json!(task.recipe_digest));
    }
    Ok(Value::Object(map))
}

pub(super) fn restrict_receipt(receipt: &Value, keys: &[&str]) -> Value {
    let mut map = Map::new();
    if let Value::Object(source) = receipt {
        for key in keys {
            if let Some(value) = source.get(*key) {
                map.insert((*key).to_string(), value.clone());
            }
        }
    }
    Value::Object(map)
}
