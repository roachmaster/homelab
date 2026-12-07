//! Trusted queued implementation-to-PR service, separate from
//! native agents (work_publication.py).
//!
//! Constructors only select narrow providers. Claimed jobs
//! alone trigger verification and publication. The optional
//! source-selected merger updates main only from an independently
//! approved exact-tree intent. No native agent receives
//! publication authority. The factory's provider construction
//! lives with the host composition (S7); this module carries
//! the worker, the job validation, and the factory's frozen
//! configuration checks.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_ports::{ChecksPort, SnapshotPort};
use crate::worker::review_worker::ReviewWorker;

use crate::publication::delivery_ops::SourceObserver;
use crate::publication::delivery_worker::ReleaseWorker;
use crate::publication::jenkins_lifecycle::IntentDrain;
use crate::publication::merge::MergeWorker;
use crate::publication::native_jenkins::{BranchProviderObject, SharedNativeCi};
use crate::publication::post_merge::PostMergeWorker;
use crate::publication::publication_clients::ProviderError;
use crate::publication::publication_clients::{
    GitHubPullRequestClient, GitRepositoryProvider, PublicationError,
};
use crate::publication::publication_config::PublicationConfig;
use crate::publication::trusted_delivery::{digest as validate_digest, validate_uid};

pub(super) fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

pub(super) fn is_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(super) fn is_digest(value: &str) -> bool {
    validate_digest(value).is_ok()
}

pub fn validate_job(config: &PublicationConfig, job: &Value) -> Result<(), PublicationError> {
    let invalid = || PublicationError::new("invalid_publication_lease");
    if !job.is_object() {
        return Err(invalid());
    }
    for name in [
        "publication_id",
        "task_id",
        "attempt_id",
        "lease_token",
        "review_id",
    ] {
        validate_uid(text(job, name)).map_err(|_| invalid())?;
    }
    if !job
        .get("plan_decision_id")
        .map(|value| value.is_null())
        .unwrap_or(false)
    {
        validate_uid(text(job, "plan_decision_id")).map_err(|_| invalid())?;
    } else if !((job
        .get("parent_task_id")
        .map(|value| !value.is_null())
        .unwrap_or(false)
        && job
            .get("feedback_id")
            .map(|value| !value.is_null())
            .unwrap_or(false))
        || job.get("direct_implementation") == Some(&json!(true)))
    {
        return Err(PublicationError::new("publication_scope_not_authorized"));
    }
    if !config.repositories.contains_key(text(job, "project_alias"))
        || !is_sha(text(job, "base_revision"))
        || !is_digest(text(job, "workspace_digest"))
        || text(job, "status") != "checking"
        || !is_sha(
            job.get("candidate_commit")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
        || !is_digest(
            job.get("gate_manifest_sha256")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
    {
        return Err(invalid());
    }
    if let Some(target) = job.get("target_publication_id") {
        if !target.is_null() {
            validate_uid(target.as_str().unwrap_or_default()).map_err(|_| invalid())?;
        }
    }
    if let Some(expected) = job.get("expected_remote_head") {
        if !expected.is_null() && !is_sha(expected.as_str().unwrap_or_default()) {
            return Err(PublicationError::new("invalid_publication_target"));
        }
    }
    if ["branch", "commit_sha", "pr_url"].iter().any(|name| {
        job.get(*name)
            .map(|value| !value.is_null())
            .unwrap_or(false)
    }) {
        return Err(PublicationError::new("publication_requires_reconciliation"));
    }
    Ok(())
}

/// The publication family's claim/renew/finish surface
/// (work_worker_store.py).
pub trait PublicationClaimPort: Send + Sync {
    fn publication_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError>;
    fn publication_claim_for_branch_policy(
        &self,
        worker_id: &str,
    ) -> Result<Option<Value>, ProviderError>;
    fn review_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError>;
    fn review_claim_for_branch_policy(
        &self,
        worker_id: &str,
    ) -> Result<Option<Value>, ProviderError>;
    fn merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError>;
    fn publication_renew(&self, job: &Value) -> Result<bool, ProviderError>;
    #[allow(clippy::too_many_arguments)]
    fn publication_finish(
        &self,
        job: &Value,
        status: &str,
        summary: &str,
        branch: Option<&str>,
        commit_sha: Option<&str>,
        pr_url: Option<&str>,
    ) -> Result<Value, ProviderError>;
}

/// Optional queue-notification surface (WorkerDB.listen/wait):
/// the host composition supplies a dedicated LISTEN connection;
/// run_forever waits on it when idle instead of polling blind.
pub trait PublicationListenerPort: Send {
    /// Wait up to `seconds` for a queue notification; true when
    /// one arrived (notifications are hints — claims re-check).
    fn wait(&mut self, seconds: f64) -> bool;
}

/// The full pull-request surface PublicationWorker drives (the
/// publication clients trait carries list_open only).
pub trait PublicationPullRequestsFull: Send {
    fn find(
        &mut self,
        job: &Value,
        head: &str,
        expected_pr_url: Option<&str>,
    ) -> Result<Option<String>, PublicationError>;
    fn create(&mut self, job: &Value, head: &str) -> Result<String, PublicationError>;
    fn list_open(&mut self, job: &Value) -> Result<Vec<Value>, PublicationError>;
    fn validated(&self, job: &Value, head: &str, value: &Value)
        -> Result<String, PublicationError>;
}

impl PublicationPullRequestsFull for GitHubPullRequestClient {
    fn find(
        &mut self,
        job: &Value,
        head: &str,
        expected_pr_url: Option<&str>,
    ) -> Result<Option<String>, PublicationError> {
        GitHubPullRequestClient::find(self, job, head, expected_pr_url)
    }
    fn create(&mut self, job: &Value, head: &str) -> Result<String, PublicationError> {
        GitHubPullRequestClient::create(self, job, head)
    }
    fn list_open(&mut self, job: &Value) -> Result<Vec<Value>, PublicationError> {
        GitHubPullRequestClient::list_open(self, job)
    }
    fn validated(
        &self,
        job: &Value,
        head: &str,
        value: &Value,
    ) -> Result<String, PublicationError> {
        GitHubPullRequestClient::validated(self, job, head, value)
    }
}

pub(super) struct ProcessFailure {
    pub(super) code: String,
    pub(super) conflict: bool,
}

pub(super) fn failure(code: &str) -> ProcessFailure {
    ProcessFailure {
        code: code.to_string(),
        conflict: false,
    }
}

pub(super) fn provider_failure(error: ProviderError) -> ProcessFailure {
    match error {
        ProviderError::Publication(publication) => ProcessFailure {
            code: publication.code().to_string(),
            conflict: crate::publication::native_jenkins::is_ownership_conflict(
                &ProviderError::Publication(publication),
            ),
        },
        ProviderError::SourceArtifacts(error) => ProcessFailure {
            code: error.code,
            conflict: false,
        },
        ProviderError::Other(message) => ProcessFailure {
            code: message,
            conflict: false,
        },
    }
}

pub struct PublicationWorker {
    pub config: PublicationConfig,
    pub store: Arc<dyn PublicationClaimPort>,
    pub snapshots: Box<dyn SnapshotPort>,
    pub git: GitRepositoryProvider,
    pub checks: Box<dyn ChecksPort>,
    pub pull_requests: GitHubPullRequestClient,
    pub candidates: ReviewedCandidateProvider,
    pub reviewer: Option<ReviewWorker>,
    pub merger: Option<MergeWorker>,
    pub native_ci: Option<SharedNativeCi>,
    pub listener: Option<Box<dyn PublicationListenerPort>>,
    pub post_merge: Option<PostMergeWorker>,
    pub source_observer: Option<SourceObserver>,
    pub release: Option<ReleaseWorker>,
    pub jenkins_drain: Option<IntentDrain>,
    pub branch_provider: Option<Box<dyn BranchProviderObject>>,
    pub stop: Arc<AtomicBool>,
    pub(super) automation: Vec<&'static str>,
    pub(super) automation_index: usize,
    pub(super) yield_post_merge: bool,
}

pub(super) fn provider_publication(error: ProviderError) -> PublicationError {
    match error {
        ProviderError::Publication(publication) => publication,
        ProviderError::Other(message) => PublicationError::new(&message),
        ProviderError::SourceArtifacts(error) => PublicationError::new(&error.code),
    }
}

pub(super) fn libc_o_nofollow() -> i32 {
    crate::publication::durable_files::O_NOFOLLOW
}

/// The PublicationWorkerFactory frozen-configuration checks
/// (provider construction itself is host composition, S7).
pub fn validate_publication_factory_config(config: &PublicationConfig) -> Result<(), String> {
    crate::worker::native_identity::NativeIdentityConfig::new(
        config.state_root(),
        &config.native_identity_protocol,
        config.native_identity_after.clone(),
    )?;
    if config.native_identity_protocol != "legacy-v1" && config.hosted_provider != "jenkins" {
        return Err("Content identity requires native Jenkins".to_string());
    }
    if config.merge_method != "merge"
        || (config.merge_enabled
            && !config
                .repositories
                .keys()
                .any(|alias| config.worker.autonomous_projects.contains(alias)))
    {
        return Err(
            "Trusted merge requires explicit verified project source selection".to_string(),
        );
    }
    if config.post_merge_enabled
        && (!config.merge_enabled
            || config.hosted_provider != "jenkins"
            || config.post_merge_jenkins_delivery_config.is_none())
    {
        return Err(
            "Post-merge verification requires explicit trusted Jenkins selection".to_string(),
        );
    }
    if (config.delivery_enabled
        && (!config.post_merge_enabled
            || ![
                "forge-sdlc-jenkins-v2",
                "forge-sdlc-jenkins-v3",
                "forge-sdlc-jenkins-v4",
            ]
            .contains(&config.jenkins_verification_profile.as_str())))
        || ((config.release_enabled || config.source_observation_enabled)
            && !config.delivery_enabled)
    {
        return Err(
            "Delivery capabilities require the unified scoped Jenkins consumer".to_string(),
        );
    }
    if config.source_observation_interval_seconds != 60
        || (config.release_enabled
            && (config.repositories.len() != 1
                || !config.repositories.contains_key("homelab")
                || config
                    .release_actor_sha256
                    .as_deref()
                    .map(|value| validate_digest(value).is_err())
                    .unwrap_or(true)))
        || (!config.release_enabled && config.release_actor_sha256.is_some())
    {
        return Err("Invalid frozen delivery capability configuration".to_string());
    }
    Ok(())
}

pub fn repositories_map(config: &PublicationConfig) -> BTreeMap<String, String> {
    config.repositories.clone()
}

mod worker;

#[cfg(test)]
pub(crate) mod tests;
