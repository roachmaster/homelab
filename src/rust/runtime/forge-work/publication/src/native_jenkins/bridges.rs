use serde_json::{json, Value};

use crate::worker::agent_branch::{AgentBranchProvider, BranchError, BranchReservation};

use crate::publication::publication_clients::{
    GitHubPullRequestClient, ProviderError, PublicationError,
};

/// Object-safe view of the worker's generic
/// `AgentBranchProvider<S>` for composition.
pub trait BranchProviderObject: Send {
    fn persistent_enabled(&self) -> bool;
    fn acquire(
        &mut self,
        job: &Value,
        review_id: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Option<BranchReservation>, BranchError>;
    fn resolve_scope_for_job(&mut self, job: &Value) -> Result<Option<Value>, BranchError>;
    fn branch_for_profile(
        &self,
        project_alias: &str,
        agent_profile: &str,
    ) -> Result<String, BranchError>;
    fn record_cache_sync(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        cache_status: &str,
        last_task_id: Option<&str>,
        last_correlation_id: Option<&str>,
    ) -> Result<Value, BranchError>;
    fn record_publication(
        &mut self,
        reservation: &BranchReservation,
        candidate_commit: Option<&str>,
        pr_url: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError>;
    fn reconcile_reservations(
        &mut self,
        pull_requests: &mut GitHubPullRequestClient,
        repositories: &std::collections::HashSet<String>,
    ) -> Result<Value, BranchError>;
}

pub(super) struct ClientPullRequests<'a>(&'a mut GitHubPullRequestClient);

impl crate::worker::agent_branch::PullRequestsPort for ClientPullRequests<'_> {
    fn list_open(&mut self, job: &Value) -> Result<Vec<Value>, BranchError> {
        crate::publication::publication_clients::PublicationPullRequestsPort::list_open(self.0, job)
            .map_err(|error| match error {
                ProviderError::Publication(publication) => {
                    BranchError::Store(publication.code().to_string())
                }
                ProviderError::Other(message) => BranchError::Store(message),
                ProviderError::SourceArtifacts(error) => BranchError::Store(error.code),
            })
    }
}

impl<S: crate::worker::agent_branch::BranchProviderPort + Send> BranchProviderObject
    for AgentBranchProvider<S>
{
    fn persistent_enabled(&self) -> bool {
        AgentBranchProvider::persistent_enabled(self)
    }
    fn acquire(
        &mut self,
        job: &Value,
        review_id: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Option<BranchReservation>, BranchError> {
        AgentBranchProvider::acquire(self, job, review_id, publication_id)
    }
    fn resolve_scope_for_job(&mut self, job: &Value) -> Result<Option<Value>, BranchError> {
        AgentBranchProvider::resolve_scope_for_job(self, job)
    }
    fn branch_for_profile(
        &self,
        project_alias: &str,
        agent_profile: &str,
    ) -> Result<String, BranchError> {
        AgentBranchProvider::branch_for_profile(self, project_alias, agent_profile)
    }
    fn record_cache_sync(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        cache_status: &str,
        last_task_id: Option<&str>,
        last_correlation_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.record_sync(
            project_alias,
            agent_profile,
            branch_name,
            None,
            None,
            None,
            None,
            None,
            Some(cache_status),
            last_task_id,
            last_correlation_id,
        )
    }
    fn record_publication(
        &mut self,
        reservation: &BranchReservation,
        candidate_commit: Option<&str>,
        pr_url: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        AgentBranchProvider::record_publication(
            self,
            reservation,
            candidate_commit,
            pr_url,
            publication_id,
        )
    }
    fn reconcile_reservations(
        &mut self,
        pull_requests: &mut GitHubPullRequestClient,
        repositories: &std::collections::HashSet<String>,
    ) -> Result<Value, BranchError> {
        AgentBranchProvider::reconcile_reservations(
            self,
            &mut ClientPullRequests(pull_requests),
            repositories,
        )
    }
}

/// Rebuild a BranchReservation from its serialized form (the
/// inverse of reservation_value, for the value-carrying ports).
pub(crate) fn reservation_from_value(value: &Value) -> Result<BranchReservation, BranchError> {
    let text = |key: &str| {
        value[key]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| BranchError::Value(format!("reservation {key} missing")))
    };
    let optional = |key: &str| value[key].as_str().map(str::to_string);
    Ok(BranchReservation {
        project_alias: text("project_alias")?,
        agent_profile: text("agent_profile")?,
        branch_name: text("branch_name")?,
        branch_scope: text("branch_scope")?,
        scope_kind: text("scope_kind")?,
        scope_id: text("scope_id")?,
        root_task_id: text("root_task_id")?,
        task_id: text("task_id")?,
        reservation_epoch: value["reservation_epoch"]
            .as_i64()
            .ok_or_else(|| BranchError::Value("reservation epoch missing".to_string()))?,
        head_commit_sha: optional("head_commit_sha"),
        active_candidate_commit: optional("active_candidate_commit"),
        active_pr_url: optional("active_pr_url"),
        reentrant: value["reentrant"].as_bool().unwrap_or(false),
        reservation_blocker: optional("reservation_blocker"),
    })
}

pub(super) fn branch_provider_error(error: BranchError) -> ProviderError {
    match error {
        BranchError::Conflict(conflict) => {
            ProviderError::Publication(PublicationError::Code(conflict.code.clone()))
        }
        other => ProviderError::Other(other.to_string()),
    }
}

/// The merge worker's branch surface over the shared provider.
impl<S: crate::worker::agent_branch::BranchProviderPort + Send>
    crate::publication::merge::MergeBranchPort for AgentBranchProvider<S>
{
    fn persistent_enabled(&self) -> bool {
        AgentBranchProvider::persistent_enabled(self)
    }

    fn verify_merge_owner(
        &mut self,
        job: &Value,
    ) -> Result<Option<crate::publication::merge::MergeReservation>, ProviderError> {
        let reservation =
            AgentBranchProvider::verify_merge_owner(self, job).map_err(branch_provider_error)?;
        Ok(
            reservation.map(|reservation| crate::publication::merge::MergeReservation {
                agent_profile: reservation.agent_profile.clone(),
                branch_name: reservation.branch_name.clone(),
                raw: reservation_value(&reservation),
            }),
        )
    }

    fn release(
        &mut self,
        reservation: &crate::publication::merge::MergeReservation,
        release_reason: &str,
        remote_open_pr_confirmed_none: bool,
        merge_commit: Option<&str>,
    ) -> Result<Value, ProviderError> {
        let reservation =
            reservation_from_value(&reservation.raw).map_err(branch_provider_error)?;
        AgentBranchProvider::release(
            self,
            &reservation,
            release_reason,
            remote_open_pr_confirmed_none,
            merge_commit,
        )
        .map_err(branch_provider_error)
    }
}

/// The git provider's branch surface over the shared provider.
impl<S: crate::worker::agent_branch::BranchProviderPort + Send>
    crate::publication::publication_clients::PublicationBranchPort for AgentBranchProvider<S>
{
    fn record_sync(
        &mut self,
        record: &crate::publication::publication_clients::BranchSyncRecord,
    ) -> crate::publication::publication_clients::ProviderResult<()> {
        AgentBranchProvider::record_sync(
            self,
            &record.project_alias,
            &record.agent_profile,
            record.branch_name.as_deref().unwrap_or_default(),
            None,
            record.fetched_main_sha.as_deref(),
            record.fetched_main_at.as_deref(),
            record.sync_status.as_deref(),
            record.conflict_paths.clone(),
            None,
            record.last_task_id.as_deref(),
            record.last_correlation_id.as_deref(),
        )
        .map(|_| ())
        .map_err(branch_provider_error)
    }

    fn verify_owner(
        &mut self,
        reservation: &Value,
    ) -> crate::publication::publication_clients::ProviderResult<()> {
        let reservation = reservation_from_value(reservation).map_err(branch_provider_error)?;
        AgentBranchProvider::verify_owner(self, &reservation)
            .map(|_| ())
            .map_err(branch_provider_error)
    }
}

pub(crate) fn reservation_value_pub(reservation: &BranchReservation) -> Value {
    reservation_value(reservation)
}

pub(super) fn reservation_value(reservation: &BranchReservation) -> Value {
    json!({
        "project_alias": reservation.project_alias,
        "agent_profile": reservation.agent_profile,
        "branch_name": reservation.branch_name,
        "branch_scope": reservation.branch_scope,
        "scope_kind": reservation.scope_kind,
        "scope_id": reservation.scope_id,
        "root_task_id": reservation.root_task_id,
        "task_id": reservation.task_id,
        "reservation_epoch": reservation.reservation_epoch,
        "head_commit_sha": reservation.head_commit_sha,
        "active_candidate_commit": reservation.active_candidate_commit,
        "active_pr_url": reservation.active_pr_url,
        "reentrant": reservation.reentrant,
        "reservation_blocker": reservation.reservation_blocker,
    })
}

pub(crate) fn is_ownership_conflict(error: &ProviderError) -> bool {
    match error {
        ProviderError::Publication(publication) => {
            publication.code().contains("ownership") || publication.code().contains("branch_owner")
        }
        ProviderError::Other(message) => {
            message.contains("ownership") || message.contains("BranchOwnershipConflict")
        }
        ProviderError::SourceArtifacts(_) => false,
    }
}
