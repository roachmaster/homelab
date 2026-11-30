//! work_provider_model_route.py: audited AGY execution
//! overlays and private stopped-source recovery.
//!
//! Original workflow authority, Plans and attempts remain
//! immutable. Quota routing uses explicitly configured
//! backups. The separate private binary-pin port resumes the
//! unchanged failed Plan recipe only after source-bound
//! installation evidence; it grants no Plan/code approval and
//! has no automatic scanner or public API.
//!
//! The filesystem proof providers (QuotaAuditProof,
//! PinnedBinaryProof) live in forge-postgres with the S4
//! delivery module's guarded reads; this module carries the
//! proof ports, the stateless PublishedQuotaProof, the
//! execution-policy provider, and the three store services.

use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use uuid::Uuid;

use crate::execution_policy::{
    changed_snapshot, sha256_canonical, BinaryPinEvidence, BinaryPinRecovery, ModelRoute,
    ModelRouteEvidence, MODEL_ROUTE_POLICY, MODEL_ROUTE_PREFIX,
};
use crate::quota_diagnostics::parse_quota_summary;
use crate::work_error::WorkError;
use crate::workflow::{
    denied, int_of, mismatch, text, uuid_of, ExecutionPolicyHook, WorkflowStore,
};
use crate::workflow_ingress::parse_ts;
use crate::workflow_policy::WorkflowCatalog;
use crate::workflow_tx::WorkflowTxFactory;

pub(super) fn not_reviewable() -> WorkError {
    WorkError::rejected(409, "not_reviewable")
}

pub(super) fn reconcile_required() -> WorkError {
    WorkError::rejected(409, "reconcile_required")
}

pub(super) fn unavailable() -> WorkError {
    WorkError::rejected(503, "unavailable")
}

pub(super) fn not_found() -> WorkError {
    WorkError::rejected(404, "not_found")
}

pub(super) fn idempotency_conflict() -> WorkError {
    WorkError::rejected(409, "idempotency_conflict")
}

type NativePredicate = dyn Fn(Option<&str>, Option<&str>, Option<&str>) -> bool + Send + Sync;

/// Python datetime.isoformat() for an aware UTC datetime:
/// seconds precision, six-digit microseconds when nonzero,
/// +00:00 offset. Inputs carry at most microsecond precision
/// (Postgres timestamptz rendering), so the conversion is
/// exact.
pub(crate) fn format_iso(nanos: i128) -> String {
    let seconds = nanos.div_euclid(1_000_000_000);
    let sub = nanos.rem_euclid(1_000_000_000);
    let days = seconds.div_euclid(86_400);
    let day_seconds = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (
        day_seconds / 3600,
        (day_seconds % 3600) / 60,
        day_seconds % 60,
    );
    if sub == 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+00:00")
    } else {
        format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{:06}+00:00",
            sub / 1000
        )
    }
}

/// Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(days: i128) -> (i128, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub(super) fn now_nanos() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as i128)
        .unwrap_or(0)
}

fn snap_text<'a>(workflow: &'a Value, key: &str) -> &'a str {
    workflow["snapshot"][key].as_str().unwrap_or("")
}

/// A key on a snapshot document itself (the effective snapshot
/// is a flat document, not a workflow row): Python reads
/// p['author_profile'] directly.
fn flat_text<'a>(document: &'a Value, key: &str) -> &'a str {
    document[key].as_str().unwrap_or("")
}

/// The stop-proof gate shared by all three services: the
/// systemd unit that ran the attempt is verifiably stopped.
pub(super) fn stop_proof_ok(receipt: &Value, attempt: &Value) -> bool {
    let proof = &receipt["stop_proof"];
    proof["scope_stopped"].as_bool() == Some(true)
        && proof["source"].as_str() == Some("systemd")
        && proof["unit_name"] == attempt["unit_name"]
}

/// checked_at parses (tz-aware) and is not before the
/// attempt's start; anything else is reconcile_required.
pub(super) fn checked_at_ok(receipt: &Value, attempt: &Value) -> bool {
    let Some(checked) = receipt["stop_proof"]["checked_at"]
        .as_str()
        .and_then(parse_ts)
    else {
        return false;
    };
    match parse_ts(text(attempt, "started_at")) {
        Some(started) => checked >= started,
        None => false,
    }
}

// ---------------------------------------------------------------------
// Bound authorities (minted inside the service transaction;
// the fused split makes the binding structural, as in F4d).

/// BoundProviderModelAuthority (kind 'provider_model_route').
pub struct BoundProviderModelAuthority {
    pub workflow_id: Uuid,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
}

impl BoundProviderModelAuthority {
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if kind != "provider_model_route"
            || uuid_of(task, "workflow_id") != self.workflow_id
            || uuid_of(task, "id") != self.task_id
            || uuid_of(task, "latest_attempt_id") != self.attempt_id
            || int_of(task, "revision") != self.revision
            || !matches!(text(task, "mode"), "plan" | "implement")
            || !matches!(text(task, "status"), "failed" | "quota_blocked")
        {
            return Err(denied());
        }
        Ok(())
    }
}

/// BoundBinaryPinAuthority (kind 'stopped_binary_pin').
pub struct BoundBinaryPinAuthority {
    pub workflow_id: Uuid,
    pub task_id: Uuid,
    pub attempt_id: Uuid,
    pub revision: i64,
}

impl BoundBinaryPinAuthority {
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if kind != "stopped_binary_pin"
            || uuid_of(task, "workflow_id") != self.workflow_id
            || uuid_of(task, "id") != self.task_id
            || uuid_of(task, "latest_attempt_id") != self.attempt_id
            || int_of(task, "revision") != self.revision
            || text(task, "mode") != "plan"
            || text(task, "status") != "failed"
        {
            return Err(denied());
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------
// Ports.

/// A trusted quota/model evidence source. `published` mirrors
/// Python's isinstance(PublishedQuotaProof) actor selection:
/// the native executor's own channel resumes as the
/// coordinator; an operator-supplied proof resumes as the
/// operator.
pub trait QuotaProofPort {
    fn acquire(
        &self,
        command: &ModelRoute,
        task: &Value,
        attempt: &Value,
        workflow: &Value,
        catalog: &dyn WorkflowCatalog,
    ) -> Result<ModelRouteEvidence, WorkError>;
    fn published(&self) -> bool {
        false
    }
}

/// A trusted immutable binary-pin evidence source.
pub trait BinaryProofPort {
    fn acquire(
        &self,
        command: &BinaryPinRecovery,
        task: &Value,
        attempt: &Value,
        workflow: &Value,
    ) -> Result<BinaryPinEvidence, WorkError>;
}

/// The delegated-author handoff (work_agent_handoff; the real
/// service lands in F5). Until then composition wires
/// NoAuthorHandoff, whose effective snapshot is the source
/// itself.
pub trait AuthorHandoffPort {
    fn effective(&self, workflow: &Value, source: &Value) -> Result<Value, WorkError>;
    fn handles_quota(&self, workflow: &Value, task: &Value) -> bool;
    fn run_once(&self, flow: &WorkflowStore) -> Result<(), WorkError>;
}

/// No delegated-author handoff configured.
pub struct NoAuthorHandoff;

impl AuthorHandoffPort for NoAuthorHandoff {
    fn effective(&self, _workflow: &Value, source: &Value) -> Result<Value, WorkError> {
        Ok(source.clone())
    }

    fn handles_quota(&self, _workflow: &Value, _task: &Value) -> bool {
        false
    }

    fn run_once(&self, _flow: &WorkflowStore) -> Result<(), WorkError> {
        Ok(())
    }
}

// ---------------------------------------------------------------------
// PublishedQuotaProof: only the native executor's exact
// normalized failed-outcome channel.

pub struct PublishedQuotaProof;

impl QuotaProofPort for PublishedQuotaProof {
    fn acquire(
        &self,
        command: &ModelRoute,
        task: &Value,
        attempt: &Value,
        workflow: &Value,
        catalog: &dyn WorkflowCatalog,
    ) -> Result<ModelRouteEvidence, WorkError> {
        let diagnostic = parse_quota_summary(attempt["summary"].as_str());
        if text(attempt, "outcome") != "quota_blocked"
            || text(task, "status") != "quota_blocked"
            || diagnostic.is_none()
            || attempt["pinned_recipe"]["backend"].as_str() != Some("antigravity")
        {
            return Err(mismatch());
        }
        let diagnostic = diagnostic.unwrap();
        let profile = catalog
            .profile(text(task, "agent_profile"))
            .ok_or_else(|| WorkError::store("quota profile missing from catalog"))?;
        let source_config_sha256 = sha256_canonical(&json!({
            "primary": profile.model,
            "backups": profile.backup_models,
            "policy": workflow["policy_digest"],
        }));
        let audit_sha256 = sha256_canonical(&json!({
            "attempt_id": command.attempt_id.to_string(),
            "diagnostic": diagnostic,
        }));
        ModelRouteEvidence::new(
            command.task_id,
            command.attempt_id,
            command.expected_revision,
            text(attempt, "recipe_digest"),
            &command.model,
            &source_config_sha256,
            diagnostic["error_sha256"].as_str().unwrap_or(""),
            &audit_sha256,
        )
        .map_err(WorkError::store)
    }

    fn published(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------
// model_snapshot: the recorded route, validated against the
// original snapshot. Any structural defect is
// reconcile_required; a changed_snapshot denial propagates
// exactly as Python's Rejected does (it is not in the caught
// exception set).

pub(crate) fn model_snapshot_from(
    rows: &[Value],
    workflow: &Value,
    catalog: &dyn WorkflowCatalog,
    native: &crate::workflow_policy::NativePolicyMatcher<'_>,
    owner: &str,
) -> Result<Value, WorkError> {
    if rows.is_empty() {
        return Ok(workflow["snapshot"].clone());
    }
    if rows.len() != 1 {
        return Err(reconcile_required());
    }
    let row = &rows[0];
    let intent = &row["intent"];
    let finish = &row["finish_receipt"];
    let Some(model) = intent["model"].as_str() else {
        return Err(reconcile_required());
    };
    let expected = changed_snapshot(&workflow["snapshot"], catalog, model, native)?;
    let source_attempt = intent["source_attempt_id"]
        .as_str()
        .and_then(|raw| Uuid::parse_str(raw).ok());
    let valid = intent["policy"].as_str() == Some(MODEL_ROUTE_POLICY)
        && intent["workflow_id"].as_str() == workflow["workflow_id"].as_str()
        && intent["owner"].as_str() == Some(owner)
        && intent["project_alias"].as_str() == workflow["project_alias"].as_str()
        && intent["original_snapshot_sha256"] == workflow["policy_digest"]
        && intent["effective_snapshot"] == expected
        && source_attempt.is_some()
        && text(row, "source_key") == format!("{MODEL_ROUTE_PREFIX}{}", source_attempt.unwrap())
        && finish["status"].as_str() == Some("provider_model_routed")
        && finish["intent_sha256"].as_str() == Some(&sha256_canonical(intent))
        && finish["receipt"]["status"].as_str() == Some("queued")
        && finish["receipt"]["task_id"] == intent["task_id"];
    if !valid {
        return Err(reconcile_required());
    }
    Ok(expected)
}

// ---------------------------------------------------------------------
// ExecutionPolicyProvider: the claim-loop overlay.

pub struct ExecutionPolicyProvider {
    catalog: Box<dyn WorkflowCatalog>,
    tx_factory: Box<dyn WorkflowTxFactory>,
    native: Box<NativePredicate>,
    owner: String,
    author_handoff: Box<dyn AuthorHandoffPort>,
}

impl ExecutionPolicyProvider {
    pub fn new(
        catalog: Box<dyn WorkflowCatalog>,
        tx_factory: Box<dyn WorkflowTxFactory>,
        native: Box<NativePredicate>,
        owner: String,
        author_handoff: Box<dyn AuthorHandoffPort>,
    ) -> Self {
        Self {
            catalog,
            tx_factory,
            native,
            owner,
            author_handoff,
        }
    }
}

/// run_once swallows exactly the Rejected statuses Python
/// swallows (403, 409, 503); everything else propagates.
fn swallow(result: Result<Value, WorkError>) -> Result<(), WorkError> {
    match result {
        Ok(_) => Ok(()),
        Err(WorkError::Rejected {
            status: 403 | 409 | 503,
            ..
        }) => Ok(()),
        Err(error) => Err(error),
    }
}

impl ExecutionPolicyHook for ExecutionPolicyProvider {
    fn run_once(&self, flow: &WorkflowStore) -> Result<(), WorkError> {
        // React only to actual published quota outcomes; never
        // probe an account.
        let rows = flow.tx_factory().quota_candidates()?;
        let targets: std::collections::HashSet<String> = flow
            .config()
            .profiles
            .iter()
            .filter_map(|(_, profile)| profile.quota_handoff_profile.clone())
            .collect();
        for row in &rows {
            let profile = flow.catalog().profile(text(row, "agent_profile"));
            if let Some(profile) = &profile {
                if profile.backend == "codex" && targets.contains(text(row, "agent_profile")) {
                    let command = ModelRoute::new(
                        text(row, "project_alias"),
                        uuid_of(row, "id"),
                        uuid_of(row, "latest_attempt_id"),
                        int_of(row, "revision"),
                        uuid_of(row, "receipt_id"),
                        text(row, "model"),
                        &format!("provider-quota-{}", text(row, "latest_attempt_id")),
                        "Continue the same delegated Codex author after a bounded quota wait.",
                    )
                    .map_err(WorkError::store)?;
                    swallow(flow.wait_or_resume_model_route(
                        &command,
                        true,
                        &*self.author_handoff,
                    ))?;
                    continue;
                }
            }
            let Some(profile) = profile else { continue };
            if profile.backup_models.is_empty() {
                continue;
            }
            let model = profile.backup_models[0].clone();
            let command = ModelRoute::new(
                text(row, "project_alias"),
                uuid_of(row, "id"),
                uuid_of(row, "latest_attempt_id"),
                int_of(row, "revision"),
                uuid_of(row, "receipt_id"),
                &model,
                &format!("provider-quota-{}", text(row, "latest_attempt_id")),
                "Continue the original task and approved Plan using the explicitly configured AGY backup.",
            )
            .map_err(WorkError::store)?;
            if text(row, "model") == profile.model {
                swallow(flow.recover_model_route(&command, &PublishedQuotaProof))?;
            } else if text(row, "model") == model {
                swallow(flow.wait_or_resume_model_route(&command, false, &*self.author_handoff))?;
            }
        }
        self.author_handoff.run_once(flow)
    }

    fn effective(&self, workflow: &Value) -> Result<Value, WorkError> {
        let source = self.tx_factory.run(true, &mut |tx| {
            let rows = tx.model_route_actions(
                text(workflow, "project_alias"),
                uuid_of(workflow, "workflow_id"),
            )?;
            model_snapshot_from(&rows, workflow, &*self.catalog, &*self.native, &self.owner)
        })?;
        self.author_handoff.effective(workflow, &source)
    }

    fn handles_quota(&self, workflow: &Value, task: &Value) -> bool {
        if self.author_handoff.handles_quota(workflow, task) {
            return true;
        }
        let Some(profile) = self.catalog.profile(text(task, "agent_profile")) else {
            return false;
        };
        profile.backend == "antigravity"
            && (!profile.backup_models.is_empty() || profile.quota_handoff_profile.is_some())
            && text(task, "agent_profile") == snap_text(workflow, "author_profile")
            && matches!(text(task, "mode"), "plan" | "implement")
            && task["workflow_review_id"].is_null()
            && text(task, "attempt_outcome") == "quota_blocked"
            && parse_quota_summary(task["attempt_summary"].as_str()).is_some()
    }
}

// ---------------------------------------------------------------------
// The three services, as WorkflowStore methods (Python's
// flow is the store; the proof/handoff ports are the
// constructor arguments).

mod store;

#[cfg(test)]
mod tests;
