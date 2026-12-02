//! work_workflow.py's recovery ingresses (F4d): the private
//! operator/automatic entry points that revive stopped work
//! without a browser override - retry_native_timeout,
//! retry_peer_verdict, retry_preparation,
//! defer_source_readiness - plus the _recover_* scans claim()
//! runs before claiming new actions.
//!
//! Each ingress runs its guard chain inside one workflow
//! transaction, mirroring the Python methods check for check
//! (including which rejection each failed check raises). The
//! Bound*Authority capabilities are validated in that same
//! transaction; the adapter validates again and writes on that same SQL
//! handle, retaining the caller's action locks and rollback boundary.
//! The scan drivers swallow only Rejected per candidate, as
//! Python does; store failures propagate.

use serde_json::Value;
use uuid::Uuid;

use crate::decision_requests::ReviewDecision;
use crate::pinned_recipe::PinnedRecipe;
use crate::work_error::WorkError;
use crate::workflow::{
    denied, int_of, ready_for_recipe, text, uuid_of, WorkflowStore, NATIVE_POLICY_DIGESTS,
};
use crate::workflow_tx::WorkflowTx;

pub(super) fn invalid() -> WorkError {
    WorkError::rejected(400, "invalid_request")
}

pub(super) fn not_reviewable() -> WorkError {
    WorkError::rejected(409, "not_reviewable")
}

pub(super) fn reconcile_required() -> WorkError {
    WorkError::rejected(409, "reconcile_required")
}

/// The [A-Za-z0-9_.-]{1,128} idempotency-key shape every
/// ingress validates.
pub(super) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// The [0-9a-f]{64} digest shape.
pub(super) fn is_digest64(value: &str) -> bool {
    value.len() == 64
        && value
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Days from civil (Howard Hinnant's algorithm), for the
/// timestamp parser below.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parse an ISO-8601 timestamp with a mandatory UTC offset
/// (the shapes Postgres renders through to_jsonb and the
/// stop-proof writer emits) into nanoseconds since the epoch.
/// A naive timestamp returns None, mirroring Python's
/// tzinfo-is-None rejection of checked_at.
pub(crate) fn parse_ts(value: &str) -> Option<i128> {
    let bytes = value.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| value.get(range)?.parse::<i64>().ok();
    let year = number(0..4)?;
    let month = number(5..7)?;
    let day = number(8..10)?;
    if bytes[10] != b'T' && bytes[10] != b' ' {
        return None;
    }
    let hour = number(11..13)?;
    let minute = number(14..16)?;
    let second = number(17..19)?;
    let mut idx = 19;
    let mut nanos: i64 = 0;
    if bytes.get(idx) == Some(&b'.') {
        idx += 1;
        let start = idx;
        while bytes.get(idx).map(|b| b.is_ascii_digit()) == Some(true) {
            idx += 1;
        }
        let fraction = value.get(start..idx)?;
        if fraction.is_empty() || fraction.len() > 9 {
            return None;
        }
        let scaled: i64 = fraction.parse().ok()?;
        nanos = scaled * 10_i64.pow(9 - fraction.len() as u32);
    }
    let rest = value.get(idx..)?;
    let offset_seconds: i64 = if rest == "Z" {
        0
    } else if rest.len() == 6
        && (rest.starts_with('+') || rest.starts_with('-'))
        && rest.as_bytes()[3] == b':'
    {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let hours: i64 = rest.get(1..3)?.parse().ok()?;
        let minutes: i64 = rest.get(4..6)?.parse().ok()?;
        sign * (hours * 3600 + minutes * 60)
    } else if rest.len() == 5 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let hours: i64 = rest.get(1..3)?.parse().ok()?;
        let minutes: i64 = rest.get(3..5)?.parse().ok()?;
        sign * (hours * 3600 + minutes * 60)
    } else {
        return None;
    };
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second
        - offset_seconds;
    Some(seconds as i128 * 1_000_000_000 + nanos as i128)
}

/// a >= b for two rendered timestamps; unparseable input is
/// false (the DB-generated values always parse).
pub(super) fn ts_ge(a: &str, b: &str) -> bool {
    match (parse_ts(a), parse_ts(b)) {
        (Some(a), Some(b)) => a >= b,
        _ => false,
    }
}

/// BoundNativeRetryAuthority: one locked, receipt-bound
/// deadline recovery (kind 'native_timeout').
pub struct BoundNativeRetryAuthority {
    pub workflow_id: Uuid,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
}

impl BoundNativeRetryAuthority {
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if kind != "native_timeout"
            || uuid_of(task, "id") != self.task_id
            || uuid_of(task, "workflow_id") != self.workflow_id
            || uuid_of(task, "latest_attempt_id") != self.attempt_id
            || int_of(task, "revision") != self.revision
            || text(task, "mode") != "implement"
            || !matches!(text(task, "status"), "needs_reconcile" | "failed")
        {
            return Err(denied());
        }
        Ok(())
    }
}

/// BoundPreparationRetryAuthority: one existing-budget check
/// retry (kind 'code'); never code-review approval authority.
pub struct BoundPreparationRetryAuthority {
    pub workflow_id: Uuid,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
    pub review_id: Uuid,
}

impl BoundPreparationRetryAuthority {
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if kind != "code"
            || uuid_of(task, "id") != self.task_id
            || uuid_of(task, "workflow_id") != self.workflow_id
            || uuid_of(task, "latest_attempt_id") != self.attempt_id
            || int_of(task, "revision") != self.revision
            || text(task, "mode") != "implement"
            || text(task, "status") != "awaiting_review"
        {
            return Err(denied());
        }
        Ok(())
    }

    pub fn validate_review_decision(
        &self,
        decision: ReviewDecision,
        review_id: Uuid,
    ) -> Result<(), WorkError> {
        if decision != ReviewDecision::RetryInfrastructure || review_id != self.review_id {
            return Err(denied());
        }
        Ok(())
    }
}

/// The workflow row the ingresses act on, checked against the
/// store owner and the request's project (Python selects with
/// all three in the WHERE clause).
pub(crate) fn workflow_in_project(
    store: &WorkflowStore,
    tx: &mut dyn WorkflowTx,
    workflow_id: Uuid,
    project: &str,
    for_update: bool,
) -> Result<Option<Value>, WorkError> {
    let workflow = tx.workflow(workflow_id, for_update)?;
    Ok(workflow.filter(|row| {
        text(row, "owner_id") == store.config().owner && text(row, "project_alias") == project
    }))
}

/// The two-role readiness gate every ingress runs before
/// delegating: both the author and reviewer recipes must be
/// covered by a fresh readiness row.
pub(super) fn require_ready(
    store: &WorkflowStore,
    tx: &mut dyn WorkflowTx,
    snapshot: &Value,
    project: &str,
) -> Result<(), WorkError> {
    let digests: Vec<String> = NATIVE_POLICY_DIGESTS
        .iter()
        .map(|d| d.to_string())
        .collect();
    let rows = tx.readiness(Some(&digests))?;
    for (profile_key, mode, entry) in [
        ("author_profile", "implement", "author_implement"),
        ("reviewer_profile", "review", "reviewer_review"),
    ] {
        let recipe = PinnedRecipe::from_snapshot(snapshot, entry, store.native())
            .map_err(WorkError::store)?;
        if !ready_for_recipe(&rows, project, text(snapshot, profile_key), mode, &recipe) {
            return Err(WorkError::rejected(503, "unavailable"));
        }
    }
    Ok(())
}

/// The author + reviewer grants, in Python's order.
pub(super) fn grant_both(
    store: &WorkflowStore,
    tx: &mut dyn WorkflowTx,
    workflow: &Value,
    snapshot: &Value,
) -> Result<(), WorkError> {
    store.grant(tx, workflow, text(snapshot, "author_profile"), "implement")?;
    store.grant(tx, workflow, text(snapshot, "reviewer_profile"), "review")?;
    Ok(())
}

mod native_timeout;
mod peer_verdict;
mod preparation;

#[cfg(test)]
mod tests;
