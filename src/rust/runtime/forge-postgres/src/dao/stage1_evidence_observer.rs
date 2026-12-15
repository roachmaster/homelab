//! Read-only PostgreSQL Stage-1 evidence observer (`PgStage1EvidenceObserver`).
//!
//! Replacement producer for the `forge-workspace-control` observer slot (Q14a-01,
//! Option B PULL). Queries migration `0099`'s read-only `SECURITY DEFINER` function
//! `forge_kernel.observe_active_workspace_stage1_evidence(...)` for one active `0098`
//! workspace claim, correlates BOTH `0092` Stage-1 attestations (`unit_test_run` and
//! `component_test_report`) on the exact claim tuple `(candidate_commit, candidate_tree,
//! artifact_sha256, policy_digest, principal)`, validates each content-addressed report
//! body, and deterministically maps the correlated pair to
//! [`BundleVerificationCompletion`].
//!
//! Fail-closed invariants:
//! - Missing active claim, superseded/expired/terminal claim, or non-`bundle_ready`
//!   workspace input => `Ok(None)`.
//! - Partial evidence (only one of `unit_test_run` / `component_test_report`) => `Ok(None)`.
//! - Any non-passing (`result != "passed"`) or malformed artifact body => `Ok(None)`.
//! - Any digest mismatch or cross-attestation divergence on claim/commit/tree/policy/principal
//!   => `Ok(None)`.

use super::kernel_store::PgKernelStore;
use crate::boot::native_transactions;
use crate::config::PgConfig;
use crate::io_client::{execute_transaction, DatabaseRow, TransactionClient, TransactionMode};
use forge_core::io_client::IoClient;
use forge_work::kernel::{VisibilityBoundary, MAX_STAGE1_REPORT_BYTES};
use forge_work::worker::workspace_sync::{BundleVerificationCompletion, VerificationLookup};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use uuid::Uuid;

/// Read-only M0099 SQL entrypoint returning authenticated Stage-1 attestation rows
/// bound to one active `0098` workspace claim and stopped `bundle_ready` checkout.
pub const OBSERVE_ACTIVE_WORKSPACE_STAGE1_EVIDENCE_SQL: &str =
    "SELECT claim_id, work_item_id, correlation_id, candidate_commit, candidate_tree_sha, \
            policy_digest, policy_version, evidence_rule, suite, execution_profile, locator, \
            sub_event_id, artifact_sha256, authenticated_principal, authenticated_db_role, \
            artifact_body \
       FROM forge_kernel.observe_active_workspace_stage1_evidence($1, $2, $3, $4, $5)";

const VERIFICATION_DIGEST_DOMAIN: &[u8] = b"forge.stage1.bundle_verification_completion.v1\n";

/// One correlated Stage-1 attestation row returned by
/// `forge_kernel.observe_active_workspace_stage1_evidence(...)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObservedStage1Attestation {
    pub claim_id: Uuid,
    pub work_item_id: Uuid,
    pub correlation_id: Uuid,
    pub candidate_commit: String,
    pub candidate_tree_sha: String,
    pub policy_digest: String,
    pub policy_version: String,
    pub evidence_rule: String,
    pub suite: String,
    pub execution_profile: String,
    pub locator: String,
    pub sub_event_id: Uuid,
    pub artifact_sha256: String,
    pub authenticated_principal: String,
    pub authenticated_db_role: String,
    pub artifact_body: Vec<u8>,
}

/// Read-only PostgreSQL-backed observer implementing the exact `VerificationLookup`
/// `IoClient` port consumed by `workspace_sync::Proxy`.
#[derive(Clone)]
pub struct PgStage1EvidenceObserver {
    owner_id: String,
    transactions: Arc<dyn TransactionClient>,
}

impl PgStage1EvidenceObserver {
    /// Validate `PgConfig` (requiring the trusted `forge_agent` role) before
    /// staging native PostgreSQL transactions.
    pub fn new(config: PgConfig) -> Result<Self, String> {
        config.validate().map_err(|error| error.to_string())?;
        if config.user != "forge_agent" {
            return Err(
                "Stage-1 evidence observer requires the trusted forge_agent ledger role".into(),
            );
        }
        let owner_id = config.owner.clone();
        Ok(Self {
            owner_id,
            transactions: native_transactions(config),
        })
    }

    /// Stage the observer over an explicit `TransactionClient` (for hermetic
    /// in-memory doubles or shared transaction providers).
    pub fn with_transactions(
        owner_id: impl Into<String>,
        transactions: Arc<dyn TransactionClient>,
    ) -> Result<Self, String> {
        let owner_id = owner_id.into();
        if owner_id.trim().is_empty() || owner_id.len() > 128 {
            return Err("Stage-1 evidence observer requires a valid owner scope".into());
        }
        Ok(Self {
            owner_id,
            transactions,
        })
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    fn fetch_active_attestations(
        &self,
        request: &VerificationLookup,
    ) -> Result<Vec<ObservedStage1Attestation>, String> {
        let scope = &request.assignment.scope;
        execute_transaction(self.transactions.as_ref(), TransactionMode::Default, |tx| {
            PgKernelStore::bind_rls_scope_tx(tx, &scope.owner, VisibilityBoundary::Internal)
                .map_err(|err| crate::error::AdapterError::OutcomeConflict(err.to_string()))?;
            let rows = tx.query_rows(
                OBSERVE_ACTIVE_WORKSPACE_STAGE1_EVIDENCE_SQL,
                &[
                    &scope.owner,
                    &scope.project,
                    &scope.agent,
                    &request.source_lease,
                    &request.main_revision,
                ],
            )?;
            rows.iter()
                .map(decode_observed_attestation)
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| error.to_string())
    }
}

impl IoClient for PgStage1EvidenceObserver {
    type Request = VerificationLookup;
    type Response = Option<BundleVerificationCompletion>;
    type Error = String;

    fn execute(
        &self,
        request: Self::Request,
    ) -> Result<Option<BundleVerificationCompletion>, String> {
        request.assignment.validate()?;
        if request.assignment.scope.owner != self.owner_id {
            return Err("workspace Stage-1 evidence observer refuses foreign owner".into());
        }
        if request.source_lease.is_nil() || !valid_hex(&request.main_revision, 40) {
            return Err("invalid workspace verification lookup identity".into());
        }
        let rows = self.fetch_active_attestations(&request)?;
        Ok(correlate_stage1_attestations(request.source_lease, &rows))
    }
}

fn decode_observed_attestation(
    row: &DatabaseRow,
) -> Result<ObservedStage1Attestation, crate::error::AdapterError> {
    let col =
        |err: crate::io_client::ColumnError| crate::error::AdapterError::Protocol(err.to_string());
    Ok(ObservedStage1Attestation {
        claim_id: row.try_get("claim_id").map_err(col)?,
        work_item_id: row.try_get("work_item_id").map_err(col)?,
        correlation_id: row.try_get("correlation_id").map_err(col)?,
        candidate_commit: row.try_get("candidate_commit").map_err(col)?,
        candidate_tree_sha: row.try_get("candidate_tree_sha").map_err(col)?,
        policy_digest: row.try_get("policy_digest").map_err(col)?,
        policy_version: row.try_get("policy_version").map_err(col)?,
        evidence_rule: row.try_get("evidence_rule").map_err(col)?,
        suite: row.try_get("suite").map_err(col)?,
        execution_profile: row.try_get("execution_profile").map_err(col)?,
        locator: row.try_get("locator").map_err(col)?,
        sub_event_id: row.try_get("sub_event_id").map_err(col)?,
        artifact_sha256: row.try_get("artifact_sha256").map_err(col)?,
        authenticated_principal: row.try_get("authenticated_principal").map_err(col)?,
        authenticated_db_role: row.try_get("authenticated_db_role").map_err(col)?,
        artifact_body: row.try_get("artifact_body").map_err(col)?,
    })
}

/// Pure, fail-closed correlation of `0092` Stage-1 attestations for one active `0098`
/// workspace claim into a [`BundleVerificationCompletion`].
pub fn correlate_stage1_attestations(
    source_lease: Uuid,
    rows: &[ObservedStage1Attestation],
) -> Option<BundleVerificationCompletion> {
    if source_lease.is_nil() || rows.is_empty() {
        return None;
    }

    let first = &rows[0];
    let mut unit: Option<&ObservedStage1Attestation> = None;
    let mut component: Option<&ObservedStage1Attestation> = None;

    for row in rows {
        if !validate_attestation_fields(row) {
            return None;
        }
        // Every row returned for this active claim must agree on the exact claim tuple.
        if row.claim_id != first.claim_id
            || row.work_item_id != first.work_item_id
            || row.correlation_id != first.correlation_id
            || row.candidate_commit != first.candidate_commit
            || row.candidate_tree_sha != first.candidate_tree_sha
            || row.policy_digest != first.policy_digest
            || row.policy_version != first.policy_version
            || row.authenticated_principal != first.authenticated_principal
            || row.authenticated_db_role != first.authenticated_db_role
        {
            return None;
        }
        // Content-addressed artifact digest check (defense-in-depth over PG's sha256 check).
        if format!("{:x}", Sha256::digest(&row.artifact_body)) != row.artifact_sha256 {
            return None;
        }
        // Strict Stage1Report JSON validation: malformed or mismatched body fails closed.
        let passed = parse_stage1_report_verdict(row)?;
        if !passed {
            continue;
        }

        let slot = match row.evidence_rule.as_str() {
            "unit_test_run" => &mut unit,
            "component_test_report" => &mut component,
            _ => return None,
        };
        if let Some(existing) = *slot {
            // Multiple passing attestations for the same rule with divergent digests fail closed.
            if existing.artifact_sha256 != row.artifact_sha256
                || existing.sub_event_id != row.sub_event_id
                || existing.locator != row.locator
            {
                return None;
            }
        } else {
            *slot = Some(row);
        }
    }

    let (Some(unit), Some(component)) = (unit, component) else {
        return None;
    };

    let verification_digest = derive_verification_digest(source_lease, unit, component);
    let completion = BundleVerificationCompletion {
        source_lease,
        verification_digest,
        verified_by: unit.authenticated_principal.clone(),
        candidate_commit: unit.candidate_commit.clone(),
        candidate_tree: unit.candidate_tree_sha.clone(),
    };
    completion.validate().ok()?;
    Some(completion)
}

/// Deterministic, domain-separated SHA-256 over the correlated active claim and both
/// Stage-1 attestations. Identical inputs reproduce the exact digest for idempotent
/// handoff retries; any differing field produces a distinct digest so M0088/M0089
/// rejects conflicting replays at the database boundary.
pub fn derive_verification_digest(
    source_lease: Uuid,
    unit: &ObservedStage1Attestation,
    component: &ObservedStage1Attestation,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(VERIFICATION_DIGEST_DOMAIN);
    let source_lease_str = source_lease.to_string();
    let claim_id_str = unit.claim_id.to_string();
    let correlation_id_str = unit.correlation_id.to_string();
    let unit_event_str = unit.sub_event_id.to_string();
    let component_event_str = component.sub_event_id.to_string();
    for field in [
        source_lease_str.as_str(),
        claim_id_str.as_str(),
        correlation_id_str.as_str(),
        unit.candidate_commit.as_str(),
        unit.candidate_tree_sha.as_str(),
        unit.policy_digest.as_str(),
        unit.policy_version.as_str(),
        unit.authenticated_principal.as_str(),
        unit_event_str.as_str(),
        unit.locator.as_str(),
        unit.artifact_sha256.as_str(),
        component_event_str.as_str(),
        component.locator.as_str(),
        component.artifact_sha256.as_str(),
    ] {
        hasher.update((field.len() as u64).to_be_bytes());
        hasher.update(field.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn validate_attestation_fields(row: &ObservedStage1Attestation) -> bool {
    !row.claim_id.is_nil()
        && !row.work_item_id.is_nil()
        && !row.correlation_id.is_nil()
        && !row.sub_event_id.is_nil()
        && valid_hex(&row.candidate_commit, 40)
        && valid_hex(&row.candidate_tree_sha, 40)
        && valid_nonzero_hex64(&row.policy_digest)
        && valid_nonzero_hex64(&row.artifact_sha256)
        && valid_bounded_text(&row.policy_version, 128)
        && valid_bounded_text(&row.suite, 128)
        && valid_bounded_text(&row.execution_profile, 128)
        && valid_bounded_text(&row.authenticated_principal, 128)
        && valid_bounded_text(&row.authenticated_db_role, 63)
        && !row.locator.is_empty()
        && row.locator.len() <= 512
        && row.locator.bytes().all(|b| b.is_ascii_graphic())
        && !row.artifact_body.is_empty()
        && row.artifact_body.len() <= MAX_STAGE1_REPORT_BYTES
}

/// Strictly validates the JSON body of a `Stage1Report` artifact against its
/// attestation metadata. Returns `Some(true)` for `"passed"`, `Some(false)` for
/// `"failed"`, and `None` on any schema violation or metadata mismatch.
fn parse_stage1_report_verdict(row: &ObservedStage1Attestation) -> Option<bool> {
    let parsed: Value = serde_json::from_slice(&row.artifact_body).ok()?;
    let obj = parsed.as_object()?;
    if obj.len() != 6 {
        return None;
    }
    if obj.get("schema_version")?.as_u64()? != 1 {
        return None;
    }
    if obj.get("policy_version")?.as_str()? != row.policy_version {
        return None;
    }
    if obj.get("suite")?.as_str()? != row.suite {
        return None;
    }
    if obj.get("execution_profile")?.as_str()? != row.execution_profile {
        return None;
    }
    if obj.get("candidate_tree_sha")?.as_str()? != row.candidate_tree_sha {
        return None;
    }
    match obj.get("result")?.as_str()? {
        "passed" => Some(true),
        "failed" => Some(false),
        _ => None,
    }
}

fn valid_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_nonzero_hex64(value: &str) -> bool {
    valid_hex(value, 64) && !value.bytes().all(|b| b == b'0')
}

fn valid_bounded_text(value: &str, max_len: usize) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && value.len() <= max_len && trimmed.len() == value.len()
}
