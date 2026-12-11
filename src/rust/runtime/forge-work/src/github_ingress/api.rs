//! Front-door `/forge/v1/dispatch` codec and variant-agreement enforcement for
//! `Forge-Destination: git.github.event.ingest` (`Forge-Contract-Version: 1`).

use super::types::{
    GitHubEventIngestAccepted, GitHubEventIngestInput, GitHubEventSource, GitHubIngestError,
    GITHUB_EVENT_INGEST_DESTINATION, GITHUB_EVENT_INGEST_KIND,
};
use serde_json::{json, Map, Value};

const ALLOWED_KEYS: [&str; 10] = [
    "kind",
    "request_id",
    "delivery_id",
    "project_alias",
    "repository",
    "ref_name",
    "before_oid",
    "after_oid",
    "source",
    "etag",
];

pub fn handles(destination: &str) -> bool {
    destination == GITHUB_EVENT_INGEST_DESTINATION
}

/// Decode a validated JSON object body against `Forge-Request-Id` and enforce
/// strict header/body variant agreement before any persistence call.
pub fn decode(
    correlation: &str,
    body: &Value,
) -> Result<GitHubEventIngestInput, GitHubIngestError> {
    let Some(obj) = body.as_object() else {
        return Err(GitHubIngestError::invalid(
            "dispatch body must be a JSON object",
        ));
    };
    for key in obj.keys() {
        if !ALLOWED_KEYS.contains(&key.as_str()) {
            return Err(GitHubIngestError::invalid(format!(
                "unknown field `{key}` in git.github.event.ingest request"
            )));
        }
    }
    let kind = req_str(obj, "kind")?;
    if kind != GITHUB_EVENT_INGEST_KIND {
        return Err(GitHubIngestError::invalid(
            "payload kind disagrees with Forge-Destination git.github.event.ingest",
        ));
    }
    let body_request_id = req_str(obj, "request_id")?;
    if body_request_id != correlation {
        return Err(GitHubIngestError::invalid(
            "payload request_id must match Forge-Request-Id header",
        ));
    }
    let input = GitHubEventIngestInput {
        request_id: body_request_id,
        delivery_id: req_str(obj, "delivery_id")?,
        project_alias: req_str(obj, "project_alias")?,
        repository: req_str(obj, "repository")?,
        ref_name: req_str(obj, "ref_name")?,
        before_oid: req_str(obj, "before_oid")?,
        after_oid: req_str(obj, "after_oid")?,
        source: GitHubEventSource::parse(&req_str(obj, "source")?)?,
        etag: opt_str(obj, "etag")?,
    };
    input.validate()?;
    Ok(input)
}

pub fn accepted_response(accepted: &GitHubEventIngestAccepted) -> (u16, Value) {
    (
        202,
        json!({
            "protocol_version": 1,
            "event": {
                "kind": "git_github_event_ingested",
                "request_id": accepted.request_id,
                "correlation_id": accepted.correlation_id.to_string(),
                "sub_event_id": accepted.sub_event_id.to_string(),
                "repository": accepted.repository,
                "ref_name": accepted.ref_name,
                "before_oid": accepted.before_oid,
                "after_oid": accepted.after_oid,
                "stream_name": accepted.stream_name,
                "subject": accepted.subject,
                "replayed": accepted.replayed,
            }
        }),
    )
}

pub fn failed(correlation: Option<&str>, error: &GitHubIngestError) -> (u16, Value) {
    let (status, code, reason) = match error {
        GitHubIngestError::Rejected {
            status,
            code,
            reason,
        } => (*status, *code, reason.as_str()),
        GitHubIngestError::Unavailable(reason) => (503, "unavailable", reason.as_str()),
    };
    let Some(correlation) = correlation else {
        return (status, json!({ "error": code }));
    };
    (
        status,
        json!({
            "protocol_version": 1,
            "event": {
                "kind": "git_github_event_ingest_failed",
                "request_id": correlation,
                "code": code,
                "reason": reason,
            }
        }),
    )
}

fn req_str(obj: &Map<String, Value>, key: &str) -> Result<String, GitHubIngestError> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| GitHubIngestError::invalid(format!("missing string field `{key}`")))
}

fn opt_str(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, GitHubIngestError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        _ => Err(GitHubIngestError::invalid(format!(
            "optional field `{key}` must be string or null"
        ))),
    }
}
