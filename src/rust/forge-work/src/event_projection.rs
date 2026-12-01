//! Pure public event projection; stored audit payloads never cross the wire.
use crate::{ActorKind, Cause, EventKind};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;
use uuid::Uuid;

pub struct EventProjectionContext<'a> {
    pub owned_attempts: &'a BTreeSet<String>,
    pub external_binding: Option<&'a Value>,
    pub workflow_id: Option<Uuid>,
    pub related_allowed: bool,
}
fn canonical_id(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    (Uuid::parse_str(text).ok()?.to_string() == text).then_some(text)
}
fn keys(value: &Value, required: &[&str], optional: &[&str]) -> bool {
    value.as_object().is_some_and(|map| {
        required.iter().all(|key| map.contains_key(*key))
            && map
                .keys()
                .all(|key| required.contains(&key.as_str()) || optional.contains(&key.as_str()))
    })
}
fn display(value: &Value, maximum: usize, empty: bool, multiline: bool) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() <= maximum
            && (empty || !text.trim().is_empty())
            && text
                .chars()
                .all(|c| !c.is_control() || multiline && matches!(c, '\n' | '\t'))
    })
}
fn projection_actor(payload: &Value, expected: &str) -> bool {
    payload.get("actor").is_none_or(|actor| {
        keys(actor, &["kind", "id"], &[])
            && actor["kind"].as_str() == Some(expected)
            && actor["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && id.chars().count() <= 128)
    })
}
fn copy(payload: &Value, names: &[&str]) -> Value {
    Value::Object(
        names
            .iter()
            .filter_map(|key| payload.get(*key).map(|v| ((*key).to_string(), v.clone())))
            .collect(),
    )
}
fn attribution(kind: EventKind, payload: &Value) -> Option<Value> {
    if !kind.requires_cause()
        && !matches!(
            kind,
            EventKind::QuotaBlocked | EventKind::BlockedPermission | EventKind::BlockedAuth
        )
    {
        return None;
    }
    let mut out = Map::new();
    if let Some(actor) = payload.get("actor").filter(|actor| {
        keys(actor, &["kind", "id"], &[])
            && actor["kind"].as_str().and_then(ActorKind::parse).is_some()
            && actor["id"].as_str().is_some_and(|id| {
                !id.is_empty()
                    && id.len() <= 128
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.:@/-".contains(&c))
            })
    }) {
        out.insert("actor".into(), actor.clone());
    }
    if payload["cause"]
        .as_str()
        .and_then(Cause::parse)
        .is_some_and(|cause| cause.allowed_for(kind))
    {
        out.insert("cause".into(), payload["cause"].clone());
        if display(&payload["cause_detail"], 512, false, false) {
            out.insert("detail".into(), payload["cause_detail"].clone());
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}
fn timestamp(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let b = text.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}
/// Admission-independent projection: the adapter supplies separately verified
/// ownership/binding facts, never facts inferred from event payloads themselves.
pub fn public_fields(
    kind: EventKind,
    payload: &Value,
    context: EventProjectionContext<'_>,
) -> Value {
    let mut out = Map::new();
    if let Some(attribution) = attribution(kind, payload) {
        out.insert("attribution".into(), attribution);
    }
    if kind == EventKind::Checkpoint {
        let native = keys(
            payload,
            &["attempt_id", "progress_sequence", "stage", "summary"],
            &["actor"],
        ) && projection_actor(payload, "worker")
            && canonical_id(&payload["attempt_id"])
                .is_some_and(|id| context.owned_attempts.contains(id))
            && payload["progress_sequence"].as_i64().is_some_and(|n| {
                (1..=128).contains(&n) && (payload["stage"] == "plan") == (n == 1)
            })
            && matches!(payload["stage"].as_str(), Some("plan" | "progress"))
            && display(&payload["summary"], 4096, false, true);
        let external = keys(
            payload,
            &["provider", "assignment_id", "generation", "summary"],
            &["actor"],
        ) && projection_actor(payload, "agent")
            && payload["provider"] == "muse-db"
            && canonical_id(&payload["assignment_id"]).is_some()
            && context.external_binding.is_some_and(|binding| {
                payload["assignment_id"] == binding["assignment_id"]
                    && payload["generation"].as_i64().is_some_and(|generation| {
                        (1..=3).contains(&generation)
                            && binding["generation"]
                                .as_i64()
                                .is_some_and(|current| generation <= current)
                    })
            })
            && display(&payload["summary"], 4096, false, true);
        let workflow = keys(
            payload,
            &["workflow_id", "phase", "summary"],
            &["actor", "related_task_id", "escalation_cause"],
        ) && projection_actor(payload, "coordinator")
            && canonical_id(&payload["workflow_id"]).is_some_and(|id| {
                context
                    .workflow_id
                    .is_some_and(|expected| expected.to_string() == id)
            })
            && matches!(
                payload["phase"].as_str(),
                Some(
                    "plan"
                        | "plan_review"
                        | "plan_revision"
                        | "implement"
                        | "checks"
                        | "code_review"
                        | "repair"
                        | "publishing"
                        | "hosted"
                        | "merging"
                        | "completed"
                        | "cancelled"
                        | "escalated"
                )
            )
            && payload.get("related_task_id").is_none_or(|id| {
                id.is_null() || context.related_allowed && canonical_id(id).is_some()
            })
            && payload.get("escalation_cause").is_none_or(|cause| {
                cause.is_null()
                    || payload["phase"] == "escalated"
                        && cause.as_str().is_some_and(|cause| {
                            crate::work_events::ESCALATION_CAUSES.contains(&cause)
                        })
            })
            && display(&payload["summary"], 4096, false, true);
        if native {
            out.insert("progress".into(),json!({"attempt_id":payload["attempt_id"],"sequence":payload["progress_sequence"],"stage":payload["stage"],"summary":payload["summary"]}));
            out.insert("progress_verified".into(), json!(true));
        } else if external {
            out.insert(
                "external_progress".into(),
                copy(
                    payload,
                    &["provider", "assignment_id", "generation", "summary"],
                ),
            );
        } else if workflow {
            let mut projected = copy(payload, &["workflow_id", "phase", "summary"]);
            for key in ["related_task_id", "escalation_cause"] {
                if let Some(value) = payload.get(key).filter(|value| !value.is_null()) {
                    projected[key] = value.clone();
                }
            }
            out.insert("workflow_progress".into(), projected);
        } else if keys(
            payload,
            &[
                "stage",
                "attempt_id",
                "extension_no",
                "previous_deadline",
                "new_deadline",
                "signal",
                "actor",
            ],
            &[],
        ) && payload["stage"] == "deadline_extended"
            && projection_actor(payload, "worker")
            && canonical_id(&payload["attempt_id"])
                .is_some_and(|id| context.owned_attempts.contains(id))
            && payload["extension_no"]
                .as_i64()
                .is_some_and(|number| (1..=64).contains(&number))
            && matches!(
                payload["signal"].as_str(),
                Some("progress_report" | "checkpoint" | "output")
            )
            && timestamp(&payload["previous_deadline"])
            && timestamp(&payload["new_deadline"])
            && payload["previous_deadline"].as_str() < payload["new_deadline"].as_str()
        {
            out.insert(
                "deadline_extension".into(),
                copy(
                    payload,
                    &[
                        "attempt_id",
                        "extension_no",
                        "previous_deadline",
                        "new_deadline",
                        "signal",
                    ],
                ),
            );
        }
    } else if kind == EventKind::Failed
        && matches!(
            payload["cause"].as_str(),
            Some(
                "malformed_output"
                    | "policy_unavailable"
                    | "context_unavailable"
                    | "resource_bound"
                    | "agent_input"
                    | "agent_failed"
            )
        )
        && payload["cause_summary"].as_str().is_some_and(|summary| {
            summary.len() <= 512
                && summary
                    .chars()
                    .all(|c| c as u32 >= 32 || matches!(c, '\t' | '\n'))
        })
    {
        out.insert(
            "failure".into(),
            json!({"cause":payload["cause"],"summary":payload["cause_summary"]}),
        );
    }
    Value::Object(out)
}

#[cfg(test)]
#[path = "event_projection_test.rs"]
mod tests;
