//! Binds CI stage evidence and returns bounded log pages.

#[cfg(test)]
use sha2::{Digest, Sha256};
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use crate::work_common::{col, run_read_tx, work_err};
use crate::work_store::PgWorkStore;

/// The stage-log page size in bytes (Python's stage log window).
const STAGE_LOG_WINDOW: usize = 32768;

/// Parses a "{sha256}.{offset}" cursor token (same pinned format as
/// the result cursor).
fn parse_token(token: &str) -> Option<(String, i64)> {
    if token.len() > 86 || !token.is_ascii() {
        return None;
    }
    let (sha, offset) = token.split_once('.')?;
    if sha.len() != 64
        || !sha
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    if offset.is_empty() || offset.len() > 8 || !offset.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if offset.len() > 1 && offset.starts_with('0') {
        return None;
    }
    Some((sha.to_string(), offset.parse().ok()?))
}

#[cfg(test)]
fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// WorkReadPort::cicd_stage_log: validates request parameters and task
/// correlation ownership, then reports stage logs unavailable now that the
/// legacy stage-log tables have been retired in migration 0082.
pub(crate) struct LogPage<'a> {
    pub stage_id: &'a str,
    pub view: &'a str,
    pub cursor_token: Option<&'a str>,
    pub limit_bytes: i64,
}

pub(crate) fn cicd_stage_log(
    store: &PgWorkStore,
    project_alias: &str,
    task_id: Uuid,
    correlation_id: Uuid,
    _action_id: Uuid,
    page: LogPage<'_>,
    _delivery_enabled: bool,
) -> Result<forge_work::work_types::StageLogView, forge_work::WorkError> {
    let LogPage {
        stage_id,
        view,
        cursor_token,
        limit_bytes,
    } = page;
    let invalid = || forge_work::WorkError::rejected(400, "invalid_request");
    if stage_id.is_empty()
        || stage_id.len() > 64
        || !stage_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
    {
        return Err(invalid());
    }
    if !["errors", "tests", "console"].contains(&view) {
        return Err(invalid());
    }
    if !(1..=STAGE_LOG_WINDOW as i64).contains(&limit_bytes) {
        return Err(invalid());
    }
    if let Some(token) = cursor_token {
        let _ = parse_token(token).ok_or_else(invalid)?;
    }
    run_read_tx(store, |tx| {
        let params: &[&(dyn ToSql + Sync)] = &[&store.owner, &project_alias, &task_id];
        let tasks = tx
            .query_rows(
                "SELECT id, correlation_id, workflow_id, repair_root_task_id FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3",
                params,
            )
            .map_err(work_err)?;
        let task = tasks
            .first()
            .ok_or_else(|| forge_work::WorkError::not_found("task"))?;
        if col::<Uuid>(task, "correlation_id")? != correlation_id {
            return Err(forge_work::WorkError::rejected(403, "denied"));
        }
        Err(forge_work::WorkError::not_found("stage log"))
    })
}

#[cfg(test)]
struct BytePage {
    content: String,
    next_cursor: Option<String>,
    prev_cursor: Option<String>,
}
#[cfg(test)]
fn page_bytes(
    bytes: &[u8],
    requested_digest: Option<&str>,
    offset: usize,
    limit: usize,
) -> Result<BytePage, forge_work::WorkError> {
    let invalid = || forge_work::WorkError::rejected(400, "invalid_request");
    let digest = sha256_hex(bytes);
    if requested_digest.is_some_and(|requested| requested != digest) {
        return Err(forge_work::WorkError::rejected(409, "result_mismatch"));
    }
    if offset > bytes.len() || limit == 0 || offset < bytes.len() && bytes[offset] & 0xC0 == 0x80 {
        return Err(invalid());
    }
    let mut end = bytes.len().min(offset.saturating_add(limit));
    while end > offset && end < bytes.len() && bytes[end] & 0xC0 == 0x80 {
        end -= 1;
    }
    if end == offset && offset < bytes.len() {
        return Err(invalid());
    }
    let content = std::str::from_utf8(&bytes[offset..end])
        .map_err(|_| forge_work::WorkError::rejected(503, "unavailable"))?
        .to_string();
    let next_cursor = (end < bytes.len()).then(|| format!("{digest}.{end}"));
    let prev_cursor = if offset > 0 {
        let mut previous = offset.saturating_sub(limit);
        while previous > 0 && previous < bytes.len() && bytes[previous] & 0xC0 == 0x80 {
            previous -= 1;
        }
        Some(format!("{digest}.{previous}"))
    } else {
        None
    };
    Ok(BytePage {
        content,
        next_cursor,
        prev_cursor,
    })
}

/// Only the task-authorized delivery projection can widen CI
/// visibility (work_store._delivery_main_binding): the delivery's
/// verification must be a dict, its verification_id a canonical
/// UUID string, and its commit_sha a 40-char lowercase hex SHA;
/// anything else binds nothing.
#[cfg(test)]
pub(crate) fn delivery_main_binding(
    delivery: Option<&serde_json::Value>,
) -> (Option<Uuid>, Option<String>) {
    let Some(delivery) = delivery else {
        return (None, None);
    };
    if delivery
        .get("verification")
        .and_then(|v| v.as_object())
        .is_none()
    {
        return (None, None);
    }
    let action = delivery.get("verification_id").and_then(|v| v.as_str());
    let commit = delivery.get("commit_sha").and_then(|v| v.as_str());
    let (Some(action), Some(commit)) = (action, commit) else {
        return (None, None);
    };
    let Ok(parsed) = Uuid::parse_str(action) else {
        return (None, None);
    };
    if parsed.to_string() != action {
        return (None, None);
    }
    let action = parsed;
    if commit.len() != 40
        || !commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return (None, None);
    }
    (Some(action), Some(commit.to_string()))
}

#[cfg(test)]
#[path = "tests/work_read_cicd.rs"]
mod tests;
