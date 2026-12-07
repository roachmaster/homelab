use super::errors::BranchError;
use serde_json::Value;

/// The scoped store surface the provider drives. Methods return
/// the store's JSON documents, as the Python store methods do.
/// task_branch_scope and agent_branch_reconcilable_reservations
/// are optional in Python (hasattr gates); the default
/// implementations reproduce the absent-method behavior.
pub trait BranchProviderPort {
    fn task_branch_scope(
        &mut self,
        _project_alias: &str,
        _task_id: &str,
    ) -> Result<Option<Value>, BranchError> {
        Ok(None)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Frozen durable branch reservation port retains every scoped identity field used by the SQL adapter."
    )]
    fn agent_branch_acquire(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        branch_scope: &str,
        scope_kind: &str,
        scope_id: &str,
        root_task_id: &str,
        task_id: &str,
        review_id: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError>;

    fn agent_branch_verify_owner(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
    ) -> Result<Value, BranchError>;

    fn agent_branch_get(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
    ) -> Result<Option<Value>, BranchError>;

    #[allow(clippy::too_many_arguments)]
    fn agent_branch_record_publication(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
        candidate_commit: Option<&str>,
        pr_url: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError>;

    #[allow(clippy::too_many_arguments)]
    fn agent_branch_upsert(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        branch_scope: &str,
        head_commit_sha: Option<&str>,
        fetched_main_sha: Option<&str>,
        fetched_main_at: Option<&str>,
        sync_status: Option<&str>,
        conflict_paths: Option<Vec<String>>,
        cache_status: Option<&str>,
        last_task_id: Option<&str>,
        last_correlation_id: Option<&str>,
    ) -> Result<Value, BranchError>;

    fn agent_branch_set_blocker(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
        blocker: Option<&str>,
    ) -> Result<Value, BranchError>;

    #[allow(clippy::too_many_arguments)]
    fn agent_branch_release(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
        release_reason: &str,
        remote_open_pr_confirmed_none: bool,
        merge_commit: Option<&str>,
    ) -> Result<Value, BranchError>;

    fn agent_branch_reconcilable_reservations(
        &mut self,
    ) -> Result<Option<Vec<Value>>, BranchError> {
        Ok(None)
    }
}

/// The pull-request probe used by reservation reconciliation.
pub trait PullRequestsPort {
    fn list_open(&mut self, job: &Value) -> Result<Vec<Value>, BranchError>;
}
