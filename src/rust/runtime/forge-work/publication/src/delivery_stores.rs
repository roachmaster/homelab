//! Store ports for the merge / post-merge / release workers
//! (the delivery family of work_worker_store.WorkStore,
//! implemented by forge-postgres over the reconciler API).
//!
//! Ports take &self: the Python store is shared between the
//! worker thread and its lease heartbeat thread, and the Pg
//! adapter opens a session per call.

use crate::publication::publication_clients::{ProviderError, PublicationError};
use serde_json::Value;

/// Lease generations are positive, signed 32-bit counters in the delivery ledger.
/// A wider or negative counter cannot authorize a different generation.
pub fn lease_generation(value: i64) -> Option<i32> {
    i32::try_from(value)
        .ok()
        .filter(|generation| *generation > 0)
}

/// The lease guard providers invoke before each effect
/// (Python's require_lease closure).
pub type RequireLease<'a> = &'a (dyn Fn() -> Result<(), PublicationError> + Send + Sync);

pub fn error_code(error: &ProviderError, fallback: &str) -> String {
    match error {
        ProviderError::Publication(error) => error.code().to_string(),
        ProviderError::Other(_) => fallback.to_string(),
        ProviderError::SourceArtifacts(error) => error.code.clone(),
    }
}

/// native_merge_failure distinguishes the outcome-conflict
/// admission rejection (Python's OutcomeConflictError) and
/// connection-class failures (the exact durable outcome may
/// be replayed once) from everything else.
#[derive(Debug, Clone, PartialEq)]
pub enum NativeMergeFailureError {
    Conflict,
    Connection(String),
    Other(String),
}

pub trait MergeStorePort: Send + Sync {
    fn merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError>;
    fn merge_renew(&self, job: &Value) -> Result<bool, ProviderError>;
    fn merge_intent(&self, job: &Value, intent: &Value) -> Result<Value, ProviderError>;
    /// Fence this lease after observing its exact unchanged Main base.
    fn merge_observed_base(&self, job: &Value, observed: &str) -> Result<bool, ProviderError>;
    fn merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
    ) -> Result<Value, ProviderError>;
    fn native_merge_failure(
        &self,
        job: &Value,
        outcome: &Value,
    ) -> Result<Value, NativeMergeFailureError>;
}

/// A protected observer has verified the exact release ref or its absence.
pub struct ObservedReleaseCandidate<'a> {
    pub project: &'a str,
    pub repository: &'a str,
    pub verification: uuid::Uuid,
    pub commit: &'a str,
    pub tree: &'a str,
    pub release_baseline: Option<&'a str>,
}

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseRefTarget {
    pub commit: String,
    pub tree: String,
}

/// Identity held across source promotion, readback, and durable settlement.
pub struct ReleaseRefAttempt<'a> {
    pub project: &'a str,
    pub repository: &'a str,
    pub commit: &'a str,
    pub tree: &'a str,
    pub previous: Option<&'a str>,
    pub token: uuid::Uuid,
}

/// Only an exact observed target permits creation of a release build order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseRefOutcome {
    PreflightUnavailable,
    Included,
    Accepted,
    DifferentRef,
    MainChanged,
    RemoteUnavailable,
}

impl ReleaseRefOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreflightUnavailable => "preflight_unavailable",
            Self::Included => "included",
            Self::Accepted => "accepted",
            Self::DifferentRef => "different_ref",
            Self::MainChanged => "main_changed",
            Self::RemoteUnavailable => "remote_unavailable",
        }
    }
}

/// The delivery + release claim families (one store in
/// Python; post-merge verification rides the delivery family
/// through DeliveryVerificationStore below).
pub trait DeliveryStorePort: Send + Sync {
    fn delivery_available(&self, owner: &str) -> Result<bool, ProviderError>;
    fn delivery_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError>;
    fn delivery_renew(&self, job: &Value) -> Result<bool, ProviderError>;
    fn delivery_start_allowed(&self, job: &Value) -> Result<bool, ProviderError>;
    fn delivery_checkpoint(&self, job: &Value, request: &Value) -> Result<bool, ProviderError>;
    fn delivery_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError>;
    fn delivery_retry_verification(
        &self,
        _job: &Value,
        _cleanup: &Value,
    ) -> Result<bool, ProviderError> {
        Ok(false)
    }
    fn delivery_project_head(&self, project_alias: &str) -> Result<Option<Value>, ProviderError>;
    fn delivery_observe(
        &self,
        project_alias: &str,
        repository: &str,
        commit_sha: &str,
        tree_sha: &str,
        expected_previous_commit: Option<&str>,
    ) -> Result<Value, ProviderError>;
    fn record_release_candidate(
        &self,
        observation: ObservedReleaseCandidate<'_>,
    ) -> Result<bool, ProviderError>;
    /// Schedule the matching admitted candidate for the exact remote release tip.
    fn observe_promoted_build(
        &self,
        project: &str,
        repository: &str,
        promoted: &str,
    ) -> Result<bool, ProviderError> {
        self.observe_release_head(project, repository, promoted, true)
    }
    fn observe_release_head(
        &self,
        project: &str,
        repository: &str,
        promoted: &str,
        on_main: bool,
    ) -> Result<bool, ProviderError>;
    fn next_release_ref(
        &self,
        project: &str,
        repository: &str,
    ) -> Result<Option<ReleaseRefTarget>, ProviderError>;
    fn claim_release_ref(&self, attempt: &ReleaseRefAttempt<'_>) -> Result<bool, ProviderError>;
    fn finish_release_ref(
        &self,
        attempt: &ReleaseRefAttempt<'_>,
        observed: Option<&str>,
        outcome: ReleaseRefOutcome,
    ) -> Result<bool, ProviderError>;
    fn delivery_release_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError>;
    fn delivery_release_renew(&self, job: &Value) -> Result<bool, ProviderError>;
    fn delivery_release_start_allowed(&self, job: &Value) -> Result<bool, ProviderError>;
    fn delivery_release_checkpoint(&self, job: &Value, plan: &Value)
        -> Result<bool, ProviderError>;
    fn delivery_release_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError>;
}

pub trait PostMergeStorePort: Send + Sync {
    fn post_merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError>;
    fn post_merge_renew(&self, job: &Value) -> Result<bool, ProviderError>;
    fn post_merge_start_allowed(&self, job: &Value) -> Result<bool, ProviderError>;
    fn post_merge_checkpoint(&self, job: &Value, request: &Value) -> Result<bool, ProviderError>;
    fn post_merge_retry(&self, _job: &Value, _cleanup: &Value) -> Result<bool, ProviderError> {
        Ok(false)
    }
    fn post_merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError>;
}

/// Select the durable delivery store without changing the
/// verified Jenkins port (work_delivery_worker.
/// DeliveryVerificationStore).
pub struct DeliveryVerificationStore {
    pub store: std::sync::Arc<dyn DeliveryStorePort>,
}

impl PostMergeStorePort for DeliveryVerificationStore {
    fn post_merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let job = self.store.delivery_claim(worker_id)?;
        Ok(job.map(|mut job| {
            // Retain the actual nullable workflow_id in the
            // durable record. This private view exists solely
            // for the already-versioned Jenkins request.
            let transport = job
                .get("transport_scope_id")
                .cloned()
                .unwrap_or(Value::Null);
            job["workflow_id"] = transport;
            job
        }))
    }

    fn post_merge_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        self.store.delivery_renew(job)
    }

    fn post_merge_start_allowed(&self, job: &Value) -> Result<bool, ProviderError> {
        self.store.delivery_start_allowed(job)
    }

    fn post_merge_checkpoint(&self, job: &Value, request: &Value) -> Result<bool, ProviderError> {
        self.store.delivery_checkpoint(job, request)
    }

    fn post_merge_retry(&self, job: &Value, cleanup: &Value) -> Result<bool, ProviderError> {
        self.store.delivery_retry_verification(job, cleanup)
    }

    fn post_merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError> {
        self.store.delivery_finish(job, status, receipt, summary)
    }
}

/// Immutable per-stage CI/CD evidence persistence (the raw
/// store's optional record_jenkins_stage_evidence capability).
pub trait StageEvidencePort: Send {
    fn record_stage_evidence(
        &mut self,
        evidence: &Value,
        chunks: &[Value],
    ) -> Result<Value, ProviderError>;
}
