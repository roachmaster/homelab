//! Admitted `git.github.event.ingest@1` service converging onto `branch.published`
//! in `PgKernelStore` / `MemoryKernelStore`.

use super::types::{
    GitHubEventIngestAccepted, GitHubEventIngestInput, GitHubIngestError,
    GITHUB_EVENT_INGEST_PRINCIPAL,
};
use crate::branch_publish::{
    record_branch_published, BranchPublishRecordInput, SOURCE_GITHUB_OBSERVER,
};
use crate::kernel::{KernelError, KernelStoreRequest, KernelStoreResponse};
use forge_core::io_client::IoClient;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub trait GitHubIngestDispatchPort: Send + Sync {
    fn ingest(
        &self,
        input: GitHubEventIngestInput,
    ) -> Result<GitHubEventIngestAccepted, GitHubIngestError>;
}

pub struct GitHubIngestService<S> {
    owner_id: String,
    allowed_projects: BTreeSet<String>,
    allowed_repositories: BTreeSet<String>,
    store: S,
    clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl<S> GitHubIngestService<S> {
    pub fn new(
        owner_id: impl Into<String>,
        allowed_projects: BTreeSet<String>,
        allowed_repositories: BTreeSet<String>,
        store: S,
    ) -> Result<Self, GitHubIngestError> {
        Self::with_clock(
            owner_id,
            allowed_projects,
            allowed_repositories,
            store,
            Arc::new(system_unix_ms),
        )
    }

    pub fn with_clock(
        owner_id: impl Into<String>,
        allowed_projects: BTreeSet<String>,
        allowed_repositories: BTreeSet<String>,
        store: S,
        clock_ms: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Result<Self, GitHubIngestError> {
        let owner_id = owner_id.into();
        if owner_id.trim().is_empty() || owner_id.len() > 128 {
            return Err(GitHubIngestError::invalid("invalid owner_id"));
        }
        if allowed_projects.is_empty() || allowed_repositories.is_empty() {
            return Err(GitHubIngestError::invalid(
                "allowed_projects and allowed_repositories must be non-empty",
            ));
        }
        Ok(Self {
            owner_id,
            allowed_projects,
            allowed_repositories,
            store,
            clock_ms,
        })
    }
}

impl<S> GitHubIngestDispatchPort for GitHubIngestService<S>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>
        + Send
        + Sync,
{
    fn ingest(
        &self,
        input: GitHubEventIngestInput,
    ) -> Result<GitHubEventIngestAccepted, GitHubIngestError> {
        let agent = input.validate()?;
        if !self.allowed_projects.contains(&input.project_alias) {
            return Err(GitHubIngestError::rejected(
                403,
                "project_not_allowed",
                format!("project `{}` is not allowed", input.project_alias),
            ));
        }
        if !self.allowed_repositories.contains(&input.repository) {
            return Err(GitHubIngestError::rejected(
                403,
                "repository_not_allowed",
                format!("repository `{}` is not allowed", input.repository),
            ));
        }
        let now_unix_ms = (self.clock_ms)();
        let receipt = record_branch_published(
            &self.store,
            &self.owner_id,
            BranchPublishRecordInput {
                project_alias: input.project_alias,
                repository: input.repository.clone(),
                ref_name: input.ref_name.clone(),
                before_oid: input.before_oid.clone(),
                after_oid: input.after_oid.clone(),
                source: SOURCE_GITHUB_OBSERVER.into(),
                agent,
                actor_id: GITHUB_EVENT_INGEST_PRINCIPAL.into(),
                tree_sha: None,
                verification_digest: None,
                delivery_id: Some(input.delivery_id),
            },
            now_unix_ms,
        )
        .map_err(map_kernel_error)?;
        Ok(GitHubEventIngestAccepted {
            request_id: input.request_id,
            correlation_id: receipt.correlation_id,
            sub_event_id: receipt.sub_event_id,
            repository: input.repository,
            ref_name: input.ref_name,
            before_oid: input.before_oid,
            after_oid: input.after_oid,
            stream_name: receipt.stream_name,
            subject: receipt.subject,
            replayed: receipt.replayed,
        })
    }
}

fn map_kernel_error(error: KernelError) -> GitHubIngestError {
    match error {
        KernelError::Validation(msg) | KernelError::PayloadCodec(msg) => {
            GitHubIngestError::invalid(msg)
        }
        KernelError::Unauthorized(msg) => GitHubIngestError::rejected(403, "denied", msg),
        KernelError::NotFound(msg) => GitHubIngestError::rejected(404, "not_found", msg),
        KernelError::Conflict(msg) => GitHubIngestError::rejected(409, "conflict", msg),
        KernelError::Store(msg) => GitHubIngestError::Unavailable(msg),
    }
}

fn system_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
