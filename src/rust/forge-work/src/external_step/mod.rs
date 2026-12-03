//! work_external_workflow.py's phase machine (_step and
//! everything it drives): trusted delivery actions, source
//! selection, review queueing/consumption, author queueing,
//! verification and merge consumption, escalation and the
//! cancel cascade. The S4-bound pieces sit behind ports:
//! ExternalVerificationPort is the work_ci_contract +
//! work_verification observation (its absence mirrors the
//! unbound composition failing the observation), and
//! validate_gate_reference is the one pure function of
//! work_ci_contract.py consumed here (S4 reuses it).

use serde_json::{json, Value};
use uuid::Uuid;

use crate::external_tx::ExternalTx;
use crate::external_workflow::{is_hex, ExternalWorkflowStore};
use crate::work_error::WorkError;
use crate::workflow::{int_of, text, uuid_of};

/// _verified_stage_observation's port: the exact stopped
/// stage evidence for a verify receipt, or an error the
/// caller turns into the no-repair escalation.
pub trait ExternalVerificationPort: Send + Sync {
    fn verified_stage_observation(
        &self,
        w: &Value,
        action: &Value,
        receipt: &Value,
    ) -> Result<Value, String>;
}

/// work_ci_contract.validate_gate_reference: a 64-hex
/// digest, or forge-sdlc-jenkins-v[1-4]:(main|detached|
/// `branch/<slug>`) as a full match.
pub fn validate_gate_reference(value: &Value) -> Result<String, WorkError> {
    let invalid = || WorkError::store("Invalid delivery gate");
    let raw = value.as_str().ok_or_else(invalid)?;
    if raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Ok(raw.to_string());
    }
    let rest = raw
        .strip_prefix("forge-sdlc-jenkins-v")
        .ok_or_else(invalid)?;
    let mut chars = rest.chars();
    match chars.next() {
        Some('1' | '2' | '3' | '4') => {}
        _ => return Err(invalid()),
    }
    if chars.next() != Some(':') {
        return Err(invalid());
    }
    let scope = chars.as_str();
    if scope == "main" || scope == "detached" {
        return Ok(raw.to_string());
    }
    let slug = scope.strip_prefix("branch/").ok_or_else(invalid)?;
    if branch_slug_valid(slug) {
        return Ok(raw.to_string());
    }
    Err(invalid())
}

/// BRANCH_SLUG_RE: [a-z0-9](?:[a-z0-9._-]{0,56}[a-z0-9])?
pub(super) fn branch_slug_valid(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    if bytes.is_empty() || bytes.len() > 58 {
        return false;
    }
    let lower = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    if !lower(bytes[0]) {
        return false;
    }
    if bytes.len() == 1 {
        return true;
    }
    lower(bytes[bytes.len() - 1])
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|b| lower(*b) || matches!(b, b'.' | b'_' | b'-'))
}

/// Python str() of a JSON value, for the few places the
/// source interpolates one (None -> 'None', True -> 'True').
pub(crate) fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(raw) => raw.clone(),
        other => other.to_string(),
    }
}

pub(super) fn state_pop(w: &mut Value, key: &str) -> Value {
    w["state"]
        .as_object_mut()
        .and_then(|state| state.remove(key))
        .unwrap_or(Value::Null)
}

pub(super) fn truncate_bytes(value: &str, limit: usize) -> String {
    let mut out = String::new();
    for ch in value.chars() {
        if out.len() + ch.len_utf8() > limit {
            break;
        }
        out.push(ch);
    }
    out
}

/// _revise's keyword options.
#[derive(Default)]
pub(crate) struct ReviseOptions {
    pub retry_kind: Option<String>,
    pub source_id: Option<String>,
    pub evidence_digest: Option<String>,
    pub passed_kinds: Vec<String>,
    pub phase_id: Option<String>,
    pub passed_phase_ids: Vec<String>,
}

impl ExternalWorkflowStore {
    fn source_key(&self, w: &Value) -> String {
        let mut key = format!(
            "{}:{}:{}",
            text(w, "active_task_id"),
            int_of(w, "plan_revisions"),
            int_of(w, "code_revisions")
        );
        if let Some(epoch) = w["state"]["operator_source_epoch"].as_str() {
            key += &format!(":{epoch}");
        }
        if let Some(epoch) = w["state"]["prepare_refresh_epoch"].as_str() {
            key += &format!(":{epoch}");
        }
        key
    }

    /// _action: the durable delivery action row for (kind,
    /// key) - expiring a stale queued/leased row first -
    /// or a fresh insert plus the queued event.
    pub(crate) fn action(
        &self,
        tx: &mut dyn ExternalTx,
        w: &Value,
        kind: &str,
        key: &str,
        request: &Value,
    ) -> Result<Value, WorkError> {
        if let Some(action) = tx.action_by_key(uuid_of(w, "workflow_id"), kind, key)? {
            let expired = tx.expire_action(uuid_of(&action, "action_id"))?;
            if expired.is_some() && kind == "verify" {
                self.cleanup_action(tx, w, &action)?;
            }
            return Ok(expired.unwrap_or(action));
        }
        let root = self.task(tx, w, Some(uuid_of(w, "root_task_id")))?;
        let action_id = Uuid::new_v4();
        let mut intent = request.clone();
        intent["workflow_id"] = json!(uuid_of(w, "workflow_id").to_string());
        intent["project_alias"] = w["project_alias"].clone();
        intent["correlation_id"] = json!(py_str(&root["correlation_id"]));
        intent["action_id"] = json!(action_id.to_string());
        let row = json!({
            "action_id": action_id.to_string(),
            "workflow_id": uuid_of(w, "workflow_id").to_string(),
            "owner_id": self.owner,
            "project_alias": text(w, "project_alias"),
            "workflow_revision": w["revision"],
            "kind": kind,
            "source_key": key,
            "intent": intent,
        });
        let result = tx.insert_action_row(&row)?;
        *self.new_actions.borrow_mut() = true;
        self.event(tx, w, &format!("Trusted {kind} action queued."), None, None)?;
        tx.notify_delivery()?;
        Ok(result)
    }

    /// _cleanup_action: queue the cancel action targeting a
    /// delivery action.
    pub(crate) fn cleanup_action(
        &self,
        tx: &mut dyn ExternalTx,
        w: &Value,
        action: &Value,
    ) -> Result<Value, WorkError> {
        let target_receipt = if action["result"].is_null() || action["result"]["receipt"].is_null()
        {
            json!({})
        } else {
            action["result"]["receipt"].clone()
        };
        self.action(
            tx,
            w,
            "cancel",
            &uuid_of(action, "action_id").to_string(),
            &json!({
                "target_action_id": uuid_of(action, "action_id").to_string(),
                "target_kind": action["kind"],
                "target_request": action["intent"],
                "target_receipt": target_receipt,
            }),
        )
    }

    /// _source: the trusted source-selection action pins
    /// state.base_revision once.
    fn source(
        &self,
        tx: &mut dyn ExternalTx,
        w: &mut Value,
        artifact: &Value,
        task: &Value,
    ) -> Result<bool, WorkError> {
        if !w["state"]["base_revision"].is_null()
            || w["state"]
                .as_object()
                .map(|state| state.contains_key("base_revision"))
                .unwrap_or(false)
        {
            return Ok(true);
        }
        let request = json!({
            "source_task_id": uuid_of(task, "id").to_string(),
            "source_assignment_id": artifact["assignment_id"],
            "source_sha256": artifact["sha256"],
            "base_revision": task["base_revision"],
        });
        let key = self.source_key(w);
        let a = self.action(tx, w, "source", &key, &request)?;
        if text(&a, "status") == "failed" {
            self.escalate(
                tx,
                w,
                &format!(
                    "Trusted source selection failed: {}",
                    text(&a["result"], "summary")
                ),
                true,
                None,
            )?;
            return Ok(false);
        }
        if text(&a, "status") != "completed" {
            return Ok(false);
        }
        let head = &a["result"]["receipt"]["base_revision"];
        if !is_hex(head, 40) {
            return Err(WorkError::store(
                "Delivery source receipt has no exact revision",
            ));
        }
        w["state"]["base_revision"] = head.clone();
        self.save(
            tx,
            w,
            "Configured source revision selected for independent review.",
            None,
            None,
            None,
        )?;
        Ok(true)
    }
}

pub(super) fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

mod delivery;
mod review;
mod step;
