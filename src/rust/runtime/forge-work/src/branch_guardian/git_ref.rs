//! Production `GitRefPort` over GitHub REST/GraphQL API + bounded local `merge-tree`.
//!
//! All ref mutations (`Promote`, `CompareAndSwapReset`) validate repository identity
//! via `GET /repos/{owner}/{repo}` and use GitHub's atomic `updateRefs` GraphQL
//! compare-and-swap (`beforeOid` / `afterOid` / `force`) with commit read-back.
//! `InspectRef` is strictly read-only. Credentials stay behind the caller-injected
//! `IoClient` transport (edge-only guardian Secret, never co-bundled with writer tokens).

use super::{
    valid_oid, BranchGuardianConfig, GitRequest, GitResponse, GuardianError, Revision, Staged,
};
use forge_core::io_client::IoClient;

/// Typed requests to the GitHub Git Data & GraphQL ref API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubRefApiRequest {
    GetRepository {
        repository: String,
    },
    GetRef {
        repository: String,
        ref_name: String,
    },
    GetCommit {
        repository: String,
        oid: String,
    },
    CreateCommit {
        repository: String,
        message: String,
        tree: String,
        parents: Vec<String>,
    },
    CreateRef {
        repository: String,
        ref_name: String,
        oid: String,
    },
    CompareAndSwapRef {
        repository: String,
        repository_id: String,
        ref_name: String,
        before_oid: String,
        after_oid: String,
        force: bool,
    },
}

/// Typed responses from the GitHub Git Data & GraphQL ref API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitHubRefApiResponse {
    Repository {
        full_name: String,
        node_id: String,
    },
    /// `None` when GitHub returns 404 (e.g. unbootstrapped `refs/heads/release`).
    Ref(Option<String>),
    Commit {
        oid: String,
        tree: String,
        parents: Vec<String>,
    },
    RefCreated {
        ref_name: String,
        oid: String,
    },
    CasUpdated {
        client_mutation_id: String,
    },
}

/// Request to compute an in-memory 3-way revert tree (`git merge-tree --write-tree`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeTreeRevertRequest {
    pub head_oid: String,
    pub culprit_oid: String,
    pub culprit_parent_oid: String,
}

/// Result of an in-memory 3-way revert tree computation (`None` on conflict).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeTreeRevertResponse {
    pub tree: Option<String>,
}

/// Default fail-closed merge-tree double when no local mirror is configured:
/// reports a conflict (`None`) so the guardian safely falls back to the
/// tree-exact healthy anchor restore.
#[derive(Clone, Copy, Debug, Default)]
pub struct FallbackConflictMergeTree;

impl IoClient for FallbackConflictMergeTree {
    type Request = MergeTreeRevertRequest;
    type Response = MergeTreeRevertResponse;
    type Error = GuardianError;

    fn execute(
        &self,
        request: MergeTreeRevertRequest,
    ) -> Result<MergeTreeRevertResponse, GuardianError> {
        if !valid_oid(&request.head_oid)
            || !valid_oid(&request.culprit_oid)
            || !valid_oid(&request.culprit_parent_oid)
        {
            return Err(GuardianError::Contract);
        }
        Ok(MergeTreeRevertResponse { tree: None })
    }
}

/// Production `GitRefPort` executing every `GitRequest` against the real GitHub
/// repository via injected `IoClient` ports.
pub struct GitHubRefPort<A, M = FallbackConflictMergeTree> {
    repository: String,
    config: BranchGuardianConfig,
    api: A,
    merge_tree: M,
}

impl<A> GitHubRefPort<A, FallbackConflictMergeTree> {
    pub fn new(
        repository: impl Into<String>,
        config: BranchGuardianConfig,
        api: A,
    ) -> Result<Self, GuardianError> {
        Self::with_merge_tree(repository, config, api, FallbackConflictMergeTree)
    }
}

impl<A, M> GitHubRefPort<A, M> {
    pub fn with_merge_tree(
        repository: impl Into<String>,
        config: BranchGuardianConfig,
        api: A,
        merge_tree: M,
    ) -> Result<Self, GuardianError> {
        let repository = repository.into();
        let valid_repo = repository.split_once('/').is_some_and(|(owner, name)| {
            !owner.is_empty() && !name.is_empty() && !name.contains('/')
        });
        if !valid_repo {
            return Err(GuardianError::Contract);
        }
        Ok(Self {
            repository,
            config,
            api,
            merge_tree,
        })
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }

    pub const fn config(&self) -> BranchGuardianConfig {
        self.config
    }
}

impl<A, M> GitHubRefPort<A, M>
where
    A: IoClient<Request = GitHubRefApiRequest, Response = GitHubRefApiResponse, Error = String>,
    M: IoClient<
        Request = MergeTreeRevertRequest,
        Response = MergeTreeRevertResponse,
        Error = GuardianError,
    >,
{
    fn checked_repository_id(&self) -> Result<String, GuardianError> {
        let resp = self
            .api
            .execute(GitHubRefApiRequest::GetRepository {
                repository: self.repository.clone(),
            })
            .map_err(|_| GuardianError::Port)?;
        match resp {
            GitHubRefApiResponse::Repository { full_name, node_id }
                if full_name == self.repository && !node_id.trim().is_empty() =>
            {
                Ok(node_id)
            }
            _ => Err(GuardianError::Contract),
        }
    }

    fn get_ref(&self, ref_name: &str) -> Result<Option<String>, GuardianError> {
        let resp = self
            .api
            .execute(GitHubRefApiRequest::GetRef {
                repository: self.repository.clone(),
                ref_name: ref_name.to_owned(),
            })
            .map_err(|_| GuardianError::Port)?;
        match resp {
            GitHubRefApiResponse::Ref(Some(oid)) if valid_oid(&oid) => Ok(Some(oid)),
            GitHubRefApiResponse::Ref(None) => Ok(None),
            _ => Err(GuardianError::Contract),
        }
    }

    fn get_commit(&self, oid: &str) -> Result<(Revision, Vec<String>), GuardianError> {
        if !valid_oid(oid) {
            return Err(GuardianError::Contract);
        }
        let resp = self
            .api
            .execute(GitHubRefApiRequest::GetCommit {
                repository: self.repository.clone(),
                oid: oid.to_owned(),
            })
            .map_err(|_| GuardianError::Port)?;
        match resp {
            GitHubRefApiResponse::Commit {
                oid: observed_oid,
                tree,
                parents,
            } if observed_oid == oid
                && valid_oid(&tree)
                && parents.iter().all(|p| valid_oid(p)) =>
            {
                Ok((
                    Revision {
                        oid: observed_oid,
                        tree,
                    },
                    parents,
                ))
            }
            _ => Err(GuardianError::Contract),
        }
    }

    fn inspect_or_stage(
        &self,
        config: BranchGuardianConfig,
        event: &super::BranchPublished,
        healthy: &Revision,
    ) -> Result<GitResponse, GuardianError> {
        if config != self.config
            || event.repository != self.repository
            || !valid_oid(&event.after_oid)
            || !valid_oid(&healthy.oid)
            || !valid_oid(&healthy.tree)
        {
            return Err(GuardianError::Contract);
        }
        let owned_ref = self.config.owned_ref();
        let head = match self.get_ref(owned_ref)? {
            Some(head_oid) => self.get_commit(&head_oid)?.0,
            None if self.config == BranchGuardianConfig::Release => healthy.clone(),
            None => return Err(GuardianError::Contract),
        };
        let (candidate, _) = self.get_commit(&event.after_oid)?;
        Ok(GitResponse::Staged(Staged {
            source_oid: event.after_oid.clone(),
            head,
            candidate,
        }))
    }
}

impl<A, M> IoClient for GitHubRefPort<A, M>
where
    A: IoClient<Request = GitHubRefApiRequest, Response = GitHubRefApiResponse, Error = String>,
    M: IoClient<
        Request = MergeTreeRevertRequest,
        Response = MergeTreeRevertResponse,
        Error = GuardianError,
    >,
{
    type Request = GitRequest;
    type Response = GitResponse;
    type Error = GuardianError;

    fn execute(&self, request: GitRequest) -> Result<GitResponse, GuardianError> {
        match request {
            GitRequest::InspectRef {
                config,
                event,
                healthy,
            }
            | GitRequest::FetchAndStage {
                config,
                event,
                healthy,
            } => self.inspect_or_stage(config, &event, &healthy),
            GitRequest::TreeExactRevertCommit { head, healthy_tree } => {
                if !valid_oid(&head.oid) || !valid_oid(&head.tree) || !valid_oid(&healthy_tree) {
                    return Err(GuardianError::Contract);
                }
                let resp = self
                    .api
                    .execute(GitHubRefApiRequest::CreateCommit {
                        repository: self.repository.clone(),
                        message: "Restore the healthy Forge branch tree".into(),
                        tree: healthy_tree.clone(),
                        parents: vec![head.oid.clone()],
                    })
                    .map_err(|_| GuardianError::Port)?;
                match resp {
                    GitHubRefApiResponse::Commit { oid, tree, parents }
                        if valid_oid(&oid)
                            && oid != head.oid
                            && tree == healthy_tree
                            && parents == [head.oid] =>
                    {
                        Ok(GitResponse::Observed(Revision { oid, tree }))
                    }
                    _ => Err(GuardianError::Contract),
                }
            }
            GitRequest::CompareAndSwapReset { expected, healthy } => {
                if self.config != BranchGuardianConfig::Rc {
                    return Err(GuardianError::Unsupported);
                }
                if !valid_oid(&expected.oid)
                    || !valid_oid(&expected.tree)
                    || !valid_oid(&healthy.oid)
                    || !valid_oid(&healthy.tree)
                {
                    return Err(GuardianError::Contract);
                }
                let repo_id = self.checked_repository_id()?;
                let resp = self
                    .api
                    .execute(GitHubRefApiRequest::CompareAndSwapRef {
                        repository: self.repository.clone(),
                        repository_id: repo_id,
                        ref_name: self.config.owned_ref().to_owned(),
                        before_oid: expected.oid,
                        after_oid: healthy.oid.clone(),
                        force: true,
                    })
                    .map_err(|_| GuardianError::Port)?;
                match resp {
                    GitHubRefApiResponse::CasUpdated { client_mutation_id }
                        if client_mutation_id == healthy.oid => {}
                    _ => return Err(GuardianError::Contract),
                }
                let (observed, _) = self.get_commit(&healthy.oid)?;
                if observed != healthy {
                    return Err(GuardianError::Contract);
                }
                Ok(GitResponse::Observed(observed))
            }
            GitRequest::Promote {
                expected,
                candidate,
            } => {
                if !valid_oid(&expected.oid)
                    || !valid_oid(&expected.tree)
                    || !valid_oid(&candidate.oid)
                    || !valid_oid(&candidate.tree)
                {
                    return Err(GuardianError::Contract);
                }
                let repo_id = self.checked_repository_id()?;
                let owned_ref = self.config.owned_ref();
                match self.get_ref(owned_ref)? {
                    None if self.config == BranchGuardianConfig::Release => {
                        let created = self
                            .api
                            .execute(GitHubRefApiRequest::CreateRef {
                                repository: self.repository.clone(),
                                ref_name: owned_ref.to_owned(),
                                oid: candidate.oid.clone(),
                            })
                            .map_err(|_| GuardianError::Port)?;
                        match created {
                            GitHubRefApiResponse::RefCreated { ref_name, oid }
                                if ref_name == owned_ref && oid == candidate.oid => {}
                            _ => return Err(GuardianError::Contract),
                        }
                    }
                    Some(current) if current == expected.oid => {
                        let updated = self
                            .api
                            .execute(GitHubRefApiRequest::CompareAndSwapRef {
                                repository: self.repository.clone(),
                                repository_id: repo_id,
                                ref_name: owned_ref.to_owned(),
                                before_oid: expected.oid,
                                after_oid: candidate.oid.clone(),
                                force: false,
                            })
                            .map_err(|_| GuardianError::Port)?;
                        match updated {
                            GitHubRefApiResponse::CasUpdated { client_mutation_id }
                                if client_mutation_id == candidate.oid => {}
                            _ => return Err(GuardianError::Contract),
                        }
                    }
                    Some(_) | None => return Err(GuardianError::Contract),
                }
                let (observed, _) = self.get_commit(&candidate.oid)?;
                if observed != candidate {
                    return Err(GuardianError::Contract);
                }
                Ok(GitResponse::Observed(observed))
            }
            GitRequest::MergeTreeRevert { head, culprit_oid } => {
                if !valid_oid(&head.oid) || !valid_oid(&head.tree) || !valid_oid(&culprit_oid) {
                    return Err(GuardianError::Contract);
                }
                let (_, parents) = self.get_commit(&culprit_oid)?;
                let Some(culprit_parent_oid) = parents.first().cloned() else {
                    return Ok(GitResponse::MergeTree { tree: None });
                };
                let merged = self.merge_tree.execute(MergeTreeRevertRequest {
                    head_oid: head.oid,
                    culprit_oid,
                    culprit_parent_oid,
                })?;
                if let Some(tree) = &merged.tree {
                    if !valid_oid(tree) {
                        return Err(GuardianError::Contract);
                    }
                }
                Ok(GitResponse::MergeTree { tree: merged.tree })
            }
        }
    }
}

/// Local bounded `git merge-tree --write-tree --merge-base=<culprit> <head> <culprit^>`
/// adapter over `forge_clients::git::GitOps`.
#[cfg(feature = "worker")]
pub struct LocalGitMergeTree<'a> {
    git: &'a dyn forge_clients::git::GitOps,
    repository: std::path::PathBuf,
}

#[cfg(feature = "worker")]
impl<'a> LocalGitMergeTree<'a> {
    pub fn new(
        git: &'a dyn forge_clients::git::GitOps,
        repository: impl Into<std::path::PathBuf>,
    ) -> Self {
        Self {
            git,
            repository: repository.into(),
        }
    }
}

#[cfg(feature = "worker")]
impl IoClient for LocalGitMergeTree<'_> {
    type Request = MergeTreeRevertRequest;
    type Response = MergeTreeRevertResponse;
    type Error = GuardianError;

    fn execute(
        &self,
        request: MergeTreeRevertRequest,
    ) -> Result<MergeTreeRevertResponse, GuardianError> {
        if !valid_oid(&request.head_oid)
            || !valid_oid(&request.culprit_oid)
            || !valid_oid(&request.culprit_parent_oid)
        {
            return Err(GuardianError::Contract);
        }
        let base_arg = format!("--merge-base={}", request.culprit_oid);
        match self.git.run_bytes(
            &self.repository,
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                &base_arg,
                &request.head_oid,
                &request.culprit_parent_oid,
            ],
        ) {
            Ok(bytes) => {
                let text = String::from_utf8(bytes).map_err(|_| GuardianError::Contract)?;
                let tree = text.lines().next().unwrap_or("").trim();
                if !valid_oid(tree) {
                    return Err(GuardianError::Contract);
                }
                Ok(MergeTreeRevertResponse {
                    tree: Some(tree.to_owned()),
                })
            }
            Err(forge_clients::git::GitError::NonZero { status, .. })
                if status.code() == Some(1) =>
            {
                Ok(MergeTreeRevertResponse { tree: None })
            }
            Err(_) => Err(GuardianError::Port),
        }
    }
}
