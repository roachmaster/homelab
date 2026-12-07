//! Provider usage rows and collector snapshot validation.

use serde_json::{Map, Value};

use super::core::{invalid, UsageResult, SAFE_ERRORS};
use super::documents::{account_activity, allowance, jobs};
use super::scalar::{boolean, enum_str, exact, identifier, text, timestamp};

const SNAPSHOT_STATES: &[&str] = &["fresh", "stale", "unknown", "unavailable", "auth_required"];

/// One provider's usage row: validated DTO fields plus the three
/// validated sub-documents (ProviderUsage in usage_types.py).
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderUsage {
    pub alias: String,
    pub label: String,
    pub provider: String,
    pub model: String,
    pub worker_state: String,
    pub active_task_id: Option<String>,
    pub snapshot_state: String,
    pub observed_at: Option<String>,
    pub source: String,
    pub version: String,
    pub last_error: Option<String>,
    pub refresh_pending: bool,
    pub allowance: Value,
    pub jobs: Value,
    pub account_activity: Value,
}

impl ProviderUsage {
    pub fn parse(value: &Value) -> UsageResult<ProviderUsage> {
        let object = exact(
            value,
            &[
                "alias",
                "label",
                "provider",
                "model",
                "worker_state",
                "active_task_id",
                "snapshot_state",
                "observed_at",
                "source",
                "version",
                "last_error",
                "refresh_pending",
                "allowance",
                "jobs",
                "account_activity",
            ],
        )?;
        let alias = identifier(&object["alias"])?;
        let label = text(&object["label"], 128, false)?;
        let provider = enum_str(
            &object["provider"],
            &["antigravity", "codex", "grok", "muse"],
        )?;
        let model = text(&object["model"], 128, false)?;
        let worker_state = enum_str(
            &object["worker_state"],
            &["idle", "running", "offline", "unknown"],
        )?;
        let active_task_id = match &object["active_task_id"] {
            Value::Null => None,
            other => match other.as_str() {
                Some(task) if super::scalar::is_uuid36(task) => Some(task.to_string()),
                _ => return invalid("invalid active usage task"),
            },
        };
        let snapshot_state = enum_str(&object["snapshot_state"], SNAPSHOT_STATES)?;
        let observed_at = timestamp(&object["observed_at"], true)?;
        if matches!(snapshot_state.as_str(), "fresh" | "stale") && observed_at.is_none() {
            return invalid("missing usage observation time");
        }
        let source = text(&object["source"], 128, false)?;
        let version = text(&object["version"], 64, false)?;
        let last_error = match &object["last_error"] {
            Value::Null => None,
            other => Some(enum_str(other, SAFE_ERRORS)?),
        };
        let refresh_pending = boolean(&object["refresh_pending"])?;
        allowance(&object["allowance"])?;
        jobs(&object["jobs"])?;
        account_activity(&object["account_activity"])?;
        // The sub-documents are cloned so later mutation of the caller's
        // value cannot change a validated row (the Python defensive copy).
        Ok(ProviderUsage {
            alias,
            label,
            provider,
            model,
            worker_state,
            active_task_id,
            snapshot_state,
            observed_at,
            source,
            version,
            last_error,
            refresh_pending,
            allowance: object["allowance"].clone(),
            jobs: object["jobs"].clone(),
            account_activity: object["account_activity"].clone(),
        })
    }

    pub fn to_dict(&self) -> Value {
        let mut object = Map::new();
        object.insert("alias".into(), Value::String(self.alias.clone()));
        object.insert("label".into(), Value::String(self.label.clone()));
        object.insert("provider".into(), Value::String(self.provider.clone()));
        object.insert("model".into(), Value::String(self.model.clone()));
        object.insert(
            "worker_state".into(),
            Value::String(self.worker_state.clone()),
        );
        object.insert(
            "active_task_id".into(),
            self.active_task_id
                .clone()
                .map_or(Value::Null, Value::String),
        );
        object.insert(
            "snapshot_state".into(),
            Value::String(self.snapshot_state.clone()),
        );
        object.insert(
            "observed_at".into(),
            self.observed_at.clone().map_or(Value::Null, Value::String),
        );
        object.insert("source".into(), Value::String(self.source.clone()));
        object.insert("version".into(), Value::String(self.version.clone()));
        object.insert(
            "last_error".into(),
            self.last_error.clone().map_or(Value::Null, Value::String),
        );
        object.insert("refresh_pending".into(), Value::Bool(self.refresh_pending));
        object.insert("allowance".into(), self.allowance.clone());
        object.insert("jobs".into(), self.jobs.clone());
        object.insert("account_activity".into(), self.account_activity.clone());
        Value::Object(object)
    }
}

/// Validate the exact 8-key collector snapshot document.
pub fn validate_snapshot(value: &Value) -> UsageResult<()> {
    let object = exact(
        value,
        &[
            "snapshot_state",
            "observed_at",
            "source",
            "version",
            "last_error",
            "allowance",
            "account_activity",
            "account_identity",
        ],
    )?;
    enum_str(&object["snapshot_state"], SNAPSHOT_STATES)?;
    timestamp(&object["observed_at"], true)?;
    text(&object["source"], 128, false)?;
    text(&object["version"], 64, false)?;
    if !object["last_error"].is_null() {
        enum_str(&object["last_error"], SAFE_ERRORS)?;
    }
    allowance(&object["allowance"])?;
    account_activity(&object["account_activity"])?;
    let identity = &object["account_identity"];
    if !identity.is_null() {
        let valid = identity.as_str().is_some_and(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        if !valid {
            return invalid("invalid usage identity");
        }
    }
    Ok(())
}

