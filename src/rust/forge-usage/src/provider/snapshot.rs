//! Provider snapshot document construction helpers.

use serde_json::{Map, Value};

use crate::rpc::{ProviderFailure, ProviderResult};
use crate::types::validate_snapshot;

pub(super) fn unknown_activity(state: &str) -> Value {
    let mut object = Map::new();
    object.insert("state".into(), Value::String(state.to_string()));
    object.insert("lifetime_tokens".into(), Value::Null);
    object.insert("daily".into(), Value::Array(Vec::new()));
    Value::Object(object)
}

pub(super) fn empty_allowance(state: &str, reason: Option<&str>) -> Value {
    let mut object = Map::new();
    object.insert("state".into(), Value::String(state.to_string()));
    object.insert(
        "reason".into(),
        reason.map_or(Value::Null, |value| Value::String(value.to_string())),
    );
    object.insert("ordinary_usage_allowed".into(), Value::Null);
    object.insert("buckets".into(), Value::Array(Vec::new()));
    Value::Object(object)
}

pub(super) struct SnapshotProvenance<'a> {
    pub(super) source: &'a str,
    pub(super) version: &'a str,
}

pub(super) fn snapshot(
    snapshot_state: &str,
    observed_at: Option<String>,
    provenance: SnapshotProvenance<'_>,
    last_error: Option<&str>,
    allowance: Value,
    activity: Value,
    account_identity: Option<String>,
) -> ProviderResult<Value> {
    let mut object = Map::new();
    object.insert(
        "snapshot_state".into(),
        Value::String(snapshot_state.to_string()),
    );
    object.insert(
        "observed_at".into(),
        observed_at.map_or(Value::Null, Value::String),
    );
    object.insert(
        "source".into(),
        Value::String(provenance.source.to_string()),
    );
    object.insert(
        "version".into(),
        Value::String(provenance.version.to_string()),
    );
    object.insert(
        "last_error".into(),
        last_error.map_or(Value::Null, |value| Value::String(value.to_string())),
    );
    object.insert("allowance".into(), allowance);
    object.insert("account_activity".into(), activity);
    object.insert(
        "account_identity".into(),
        account_identity.map_or(Value::Null, Value::String),
    );
    let value = Value::Object(object);
    validate_snapshot(&value).map_err(|_| ProviderFailure::new("malformed_metadata"))?;
    Ok(value)
}
