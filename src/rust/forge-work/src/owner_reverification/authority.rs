use serde_json::Value;
use uuid::Uuid;

use crate::decision_requests::ReviewDecision;
use crate::execution_policy::sha256_canonical;
use crate::owner_control::is_int;
use crate::work_error::WorkError;
use crate::workflow::{bool_of, denied, int_of, text, uuid_of};
use crate::workflow_ingress::BoundPreparationRetryAuthority;

use super::failure::failed_ci;
use super::support::{not_reviewable, opt_uuid, reconcile_required, source_identity_of};

/// BoundOwnerVerificationAuthority: an unserializable
/// capability bound to one locked failed review and counter.
/// The admission marker is module-private: only recover()
/// mints one, after the full locked-chain proof (Python
/// raises TypeError without _OWNER_ADMISSION).
pub struct BoundOwnerVerificationAuthority {
    inner: BoundPreparationRetryAuthority,
    owner_id: String,
    project_alias: String,
    infrastructure_retries: i64,
    candidate_commit: String,
    gate_manifest_sha256: String,
    verification_sha256: String,
    source_identity: Vec<Value>,
    admitted: bool,
}

impl BoundOwnerVerificationAuthority {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn admit(
        inner: BoundPreparationRetryAuthority,
        owner_id: String,
        project_alias: String,
        infrastructure_retries: i64,
        candidate_commit: String,
        gate_manifest_sha256: String,
        verification_sha256: String,
        source_identity: Vec<Value>,
    ) -> Self {
        Self {
            inner,
            owner_id,
            project_alias,
            infrastructure_retries,
            candidate_commit,
            gate_manifest_sha256,
            verification_sha256,
            source_identity,
            admitted: true,
        }
    }

    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    pub fn project_alias(&self) -> &str {
        &self.project_alias
    }

    /// The task binding plus the owner binding (the adapter
    /// additionally scopes every query by its own store
    /// owner, Python's authority.store check).
    pub fn validate(&self, task: &Value, kind: &str) -> Result<(), WorkError> {
        if !self.admitted {
            return Err(denied());
        }
        self.inner.validate(task, kind)?;
        if text(task, "owner_id") != self.owner_id
            || text(task, "project_alias") != self.project_alias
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
        self.inner.validate_review_decision(decision, review_id)
    }

    /// validate_append over pre-fetched rows (the adapter
    /// fetches max_review_no and the attempt probe inside
    /// its own transaction): the review must be the exact
    /// bound failed review, under the manual counter cap,
    /// with a witnessed CI failure and a stopped attempt.
    pub fn validate_append_rows(
        &self,
        task: &Value,
        review: &Value,
        max_review_no: Option<i64>,
        attempt: Option<&Value>,
    ) -> Result<(), WorkError> {
        self.validate(task, "code")?;
        self.validate_review_decision(
            ReviewDecision::RetryInfrastructure,
            uuid_of(review, "review_id"),
        )?;
        let retries = &review["infrastructure_retries"];
        if text(review, "phase") != "local"
            || text(review, "status") != "handoff"
            || text(review, "reason") != "no_progress"
            || source_identity_of(review) != self.source_identity
            || opt_uuid(review, "attempt_id") != Some(self.inner.attempt_id)
            || int_of(review, "source_revision") != self.inner.revision
            || text(review, "candidate_commit") != self.candidate_commit
            || text(review, "gate_manifest_sha256") != self.gate_manifest_sha256
            || sha256_canonical(&review["verification"]) != self.verification_sha256
            || !is_int(retries)
            || retries.as_i64() != Some(self.infrastructure_retries)
            || !(0..32).contains(&self.infrastructure_retries)
        {
            return Err(not_reviewable());
        }
        failed_ci(review)?;
        if max_review_no != Some(int_of(review, "review_no")) {
            return Err(not_reviewable());
        }
        let attempt_ok = attempt
            .map(|attempt| {
                text(attempt, "phase") == "stopped"
                    && !bool_of(attempt, "reservation_active")
                    && attempt["lease_expires_at"].is_null()
                    && attempt["result_sha256"] == review["parent_result_sha256"]
            })
            .unwrap_or(false);
        if !attempt_ok {
            return Err(reconcile_required());
        }
        Ok(())
    }
}
