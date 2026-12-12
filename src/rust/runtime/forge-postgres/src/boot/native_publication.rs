//! Production composition for the native publication and Main merge queues.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use forge_core::provider::Factory;
use serde_json::json;

use forge_work::worker::agent_branch::{AgentBranchProvider, PERSISTENT_BRANCH_POLICY};
use forge_work::worker::config::WorkerConfig;
use forge_work::worker::consumer_cache::configured_consumer_caches;
use forge_work::worker::native_identity::NativeIdentityConfig;
use forge_work::worker::ports_runtime::{SupervisorPort, SystemCommandPort};
use forge_work::worker::review_candidate::ReviewedCandidateProvider;
use forge_work::worker::review_ports::{
    ChecksPort, ContentIdentityPort, HostedChecksPort, NativeCiPort, RepairSourcesPort,
};
use forge_work::worker::review_worker::{ReviewConfig, ReviewWorker};
use forge_work::worker::supervisor::SystemdSupervisor;

use forge_work::publication::artifact_source::{GitArtifactGitPort, SourceLimits};
use forge_work::publication::delivery_ops::{
    create_release_provider, RootActorPort, SourceObserver,
};
use forge_work::publication::delivery_stores::{DeliveryStorePort, MergeStorePort};
use forge_work::publication::delivery_worker::ReleaseWorker;
use forge_work::publication::durable_files::effective_uid;
use forge_work::publication::external_identity::GitArtifactsProvider;
use forge_work::publication::hosted_checks::GitHubHostedChecksProvider;
use forge_work::publication::merge::{GitHubExactTreeMergeProvider, MergeBranchPort, MergeWorker};
use forge_work::publication::native_identity_provider::{
    NativeVerificationIdentityFactory, NativeVerificationIdentityProvider,
};
use forge_work::publication::native_jenkins::{
    create_native_jenkins, BranchProviderObject, NativeJenkinsOptions, SharedNativeCi,
};
use forge_work::publication::native_repair::BranchFirstRepairProvider;
use forge_work::publication::post_merge::StageEvidenceContext;
use forge_work::publication::post_merge_provider::PostMergeProviderFactory;
use forge_work::publication::publication::PublicationWorker;
use forge_work::publication::publication_checks::IsolatedCheckRunner;
use forge_work::publication::publication_clients::{
    CodingWorkspacesAdapter, CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider,
    PublicationBranchPort, SharedSnapshots, WorkspaceSnapshotProvider,
};
use forge_work::publication::publication_config::PublicationConfig;
use forge_work::publication::source_revision::VerifiedSourceSyncProvider;

use super::{executor, git_port, provider_string};
use crate::boot::DatabaseSessionFactory;
use crate::delivery_workers_adapter::PgDeliveryWorkers;
use crate::external_delivery_adapter::PgBranchProvider;
use crate::publication_store_adapter::{PgNativeCiStore, PgPublicationStore};
use crate::review_store::PgReviewStore;
use crate::worker_composition::pg_config_for;

type FactoryResult<T> = Result<T, String>;
type ExecutorFactory = Arc<dyn Fn() -> Box<dyn CommandExecutor> + Send + Sync>;
type SupervisorFactory =
    Arc<dyn Fn(&WorkerConfig) -> FactoryResult<Box<dyn SupervisorPort + Send>> + Send + Sync>;
/// I/O selected by the publication host before worker construction.
pub(in crate::boot) struct PublicationCompositionDeps {
    pub(in crate::boot) sessions: DatabaseSessionFactory,
    pub(in crate::boot) make_executor: ExecutorFactory,
    pub(in crate::boot) make_supervisor: SupervisorFactory,
    pub(in crate::boot) git_port: Arc<dyn GitArtifactGitPort + Send + Sync>,
}

/// The systemd supervisor behind a mutex so it satisfies the
/// publication ports' Send bound (Python shares one supervisor
/// object the same way).
struct SharedSupervisor(Mutex<SystemdSupervisor>);

impl SupervisorPort for SharedSupervisor {
    fn enforces_coding_sandbox(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .enforces_coding_sandbox()
    }

    fn argv(
        &mut self,
        lease: &forge_work::worker::Lease,
        invocation: &forge_work::worker::types::Invocation,
    ) -> Result<Vec<String>, forge_work::worker::error::WorkerError> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .argv(lease, invocation)
    }

    fn proof(
        &mut self,
        unit_name: &str,
    ) -> Result<forge_work::worker::types::StopProof, forge_work::worker::error::WorkerError> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .proof(unit_name)
    }

    fn stop(
        &mut self,
        unit_name: &str,
    ) -> Result<forge_work::worker::types::StopProof, forge_work::worker::error::WorkerError> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stop(unit_name)
    }
}

pub(in crate::boot) fn supervisor(
    worker: &WorkerConfig,
) -> FactoryResult<Box<dyn SupervisorPort + Send>> {
    let caches = configured_consumer_caches(worker).map_err(|error| error.to_string())?;
    Ok(Box::new(SharedSupervisor(Mutex::new(
        SystemdSupervisor::new(
            worker.clone(),
            Box::new(SystemCommandPort),
            Some(Box::new(caches)),
        ),
    ))))
}

fn projects_map(config: &PublicationConfig) -> BTreeMap<String, PathBuf> {
    config
        .worker
        .projects
        .iter()
        .map(|(alias, path)| (alias.clone(), path.clone()))
        .collect()
}

fn make_identity_provider(
    config: &PublicationConfig,
    git: Arc<dyn GitArtifactGitPort + Send + Sync>,
) -> FactoryResult<Option<NativeVerificationIdentityProvider>> {
    if config.hosted_provider != "jenkins" || config.native_identity_protocol != "content-v2" {
        return Ok(None);
    }
    let identity_config = NativeIdentityConfig::new(
        config.state_root(),
        &config.native_identity_protocol,
        config.native_identity_after.clone(),
    )?;
    let factory = NativeVerificationIdentityFactory {
        config: identity_config,
        owner: effective_uid(),
    };
    Ok(Some(factory.create(Box::new(GitArtifactsProvider {
        git,
        limits: SourceLimits::default(),
    }))))
}

fn make_candidates(
    config: &PublicationConfig,
    deps: &PublicationCompositionDeps,
) -> FactoryResult<ReviewedCandidateProvider> {
    let identities = make_identity_provider(config, Arc::clone(&deps.git_port))?
        .map(|provider| Box::new(provider) as Box<dyn ContentIdentityPort>);
    Ok(ReviewedCandidateProvider::new(
        config.state_root(),
        json!(config.checks),
        json!(config.required_hosted_checks),
        config.jenkins_verification_profile.clone(),
        projects_map(config),
        Box::new(make_git(config, (deps.make_executor)(), None)),
        identities,
    ))
}

fn make_git(
    config: &PublicationConfig,
    exec: Box<dyn CommandExecutor>,
    branch_provider: Option<Box<dyn PublicationBranchPort>>,
) -> GitRepositoryProvider {
    GitRepositoryProvider::new(config.clone(), exec, None, branch_provider)
}

fn make_branch_provider(
    config: &PublicationConfig,
    sessions: &DatabaseSessionFactory,
) -> FactoryResult<Option<AgentBranchProvider<PgBranchProvider>>> {
    if config.branch_policy != PERSISTENT_BRANCH_POLICY {
        return Ok(None);
    }
    let policy = config.resolved_branch_policy()?;
    let session = sessions.create().map_err(|error| error.to_string())?;
    Ok(Some(AgentBranchProvider::new(
        policy,
        PgBranchProvider::new(session),
    )))
}

/// Compose the native review, publication and Main queues on one reconciler scope.
pub fn create_publication_worker(
    config: &PublicationConfig,
    stop: Arc<AtomicBool>,
) -> FactoryResult<PublicationWorker> {
    create_publication_worker_with(
        config,
        stop,
        PublicationCompositionDeps {
            sessions: DatabaseSessionFactory::new(pg_config_for(&config.worker, true)),
            make_executor: Arc::new(executor),
            make_supervisor: Arc::new(supervisor),
            git_port: git_port(),
        },
    )
}

pub(in crate::boot) fn create_publication_worker_with(
    config: &PublicationConfig,
    stop: Arc<AtomicBool>,
    deps: PublicationCompositionDeps,
) -> FactoryResult<PublicationWorker> {
    let state_root = config.state_root();
    if !state_root.exists() {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&state_root)
            .map_err(|_| "publication_state_unavailable".to_string())?;
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let metadata = std::fs::symlink_metadata(&state_root)
            .map_err(|_| "publication_state_unavailable".to_string())?;
        if metadata.file_type().is_symlink() || metadata.permissions().mode() & 0o077 != 0 {
            return Err("publication_state_unavailable".to_string());
        }
    }

    let workspaces = CodingWorkspacesAdapter::new(config.worker.clone());
    workspaces.prepare().map_err(|error| error.to_string())?;
    let snapshots = SharedSnapshots::new(WorkspaceSnapshotProvider::new(
        Box::new(workspaces),
        (deps.make_executor)(),
    ));

    let store = Arc::new(PgPublicationStore::with_sessions(deps.sessions.clone()));
    let delivery_store = Arc::new(PgDeliveryWorkers::with_sessions(deps.sessions.clone()));

    let git = make_git(
        config,
        (deps.make_executor)(),
        make_branch_provider(config, &deps.sessions)?
            .map(|provider| Box::new(provider) as Box<dyn PublicationBranchPort>),
    );
    let pulls = GitHubPullRequestClient::new(config.clone(), (deps.make_executor)());

    let mut native_shared: Option<SharedNativeCi> = None;
    let mut repair_for_review: Option<Box<dyn RepairSourcesPort>> = None;
    let mut repair_for_merge: Option<Box<dyn forge_work::publication::merge::MergeRepairPort>> =
        None;
    let reviewer_checks: Box<dyn ChecksPort>;
    let worker_checks: Box<dyn ChecksPort>;
    let reviewer_hosted: Option<Box<dyn HostedChecksPort>>;
    let reviewer_native: Option<Box<dyn NativeCiPort>>;
    let merge_hosted: Box<dyn HostedChecksPort>;

    if config.hosted_provider == "jenkins" {
        let options = NativeJenkinsOptions {
            client: Some(GitHubPullRequestClient::new(
                config.clone(),
                (deps.make_executor)(),
            )),
            stop: Some(Arc::clone(&stop)),
            jenkins_instance: None,
            identity_provider: make_identity_provider(config, Arc::clone(&deps.git_port))?,
            branch_provider: make_branch_provider(config, &deps.sessions)?
                .map(|provider| Box::new(provider) as Box<dyn BranchProviderObject>),
            execute: (deps.make_executor)(),
            git_port: Arc::clone(&deps.git_port),
        };
        let native = create_native_jenkins(
            config,
            Box::new(PgNativeCiStore::with_sessions(deps.sessions.clone())),
            make_git(config, (deps.make_executor)(), None),
            make_candidates(config, &deps)?,
            (deps.make_supervisor)(&config.worker)?,
            options,
        )?;
        let shared = SharedNativeCi::new(native);
        if config.native_delivery_mode == "branch-first-v1" {
            let repair = || -> FactoryResult<BranchFirstRepairProvider> {
                Ok(BranchFirstRepairProvider::new(
                    config.clone(),
                    make_git(config, (deps.make_executor)(), None),
                    make_candidates(config, &deps)?,
                    Box::new(shared.clone()),
                ))
            };
            repair_for_review = Some(Box::new(repair()?));
            repair_for_merge = Some(Box::new(repair()?));
        }
        reviewer_checks = Box::new(shared.clone());
        worker_checks = Box::new(shared.clone());
        reviewer_hosted = Some(Box::new(shared.clone()));
        reviewer_native = Some(Box::new(shared.clone()));
        merge_hosted = Box::new(shared.clone());
        native_shared = Some(shared);
    } else {
        reviewer_checks = Box::new(IsolatedCheckRunner::new(
            config.clone(),
            (deps.make_supervisor)(&config.worker)?,
        ));
        worker_checks = Box::new(IsolatedCheckRunner::new(
            config.clone(),
            (deps.make_supervisor)(&config.worker)?,
        ));
        reviewer_hosted = Some(Box::new(GitHubHostedChecksProvider::new(
            config.clone(),
            (deps.make_executor)(),
            (deps.make_executor)(),
        )));
        reviewer_native = None;
        merge_hosted = Box::new(GitHubHostedChecksProvider::new(
            config.clone(),
            (deps.make_executor)(),
            (deps.make_executor)(),
        ));
    }

    let mut review_config = ReviewConfig::new(
        config.repositories.keys().cloned().collect(),
        config
            .required_hosted_checks
            .iter()
            .map(|row| json!([row[0], row[1], row[2]]))
            .collect(),
        json!(config.checks),
        state_root.clone(),
        projects_map(config),
    );
    review_config.jenkins_verification_profile = config.jenkins_verification_profile.clone();
    review_config.native_identity_protocol = config.native_identity_protocol.clone();
    review_config.native_delivery_mode = config.native_delivery_mode.clone();
    let reviewer = ReviewWorker::new(
        review_config,
        Arc::new(PgReviewStore::new(deps.sessions.clone())),
        Box::new(snapshots.clone()),
        Box::new(make_git(config, (deps.make_executor)(), None)),
        reviewer_checks,
        make_candidates(config, &deps)?,
        reviewer_hosted,
        reviewer_native,
        repair_for_review,
        make_branch_provider(config, &deps.sessions)?.map(|provider| {
            Box::new(provider) as Box<dyn forge_work::worker::review_ports::ReviewBranchPort>
        }),
        Arc::clone(&stop),
    );

    let merger = if config.merge_enabled {
        let defects = crate::PgDefectDlqStore::with_transactions(
            config.worker.owner.clone(),
            Arc::new(deps.sessions.clone()),
        );
        let provider = GitHubExactTreeMergeProvider {
            config: config.clone(),
            client: GitHubPullRequestClient::new(config.clone(), (deps.make_executor)()),
            git: make_git(config, (deps.make_executor)(), None),
            candidates: make_candidates(config, &deps)?,
            hosted: merge_hosted,
            now: Box::new(|| chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
            require_clear_main: Some(Box::new(move |job| {
                let project = job["project_alias"].as_str().ok_or_else(|| {
                    forge_work::publication::publication_clients::PublicationError::new(
                        "invalid_merge_project",
                    )
                })?;
                let branch = job["branch_name"].as_str().and_then(|branch| {
                    let branch = branch.strip_prefix("refs/heads/").unwrap_or(branch);
                    branch
                        .strip_prefix("feature/")
                        .filter(|agent| forge_work::branch_guardian::dlq::is_valid_agent(agent))
                        .map(|_| format!("refs/heads/{branch}"))
                });
                let open = defects
                    .open_defect(project, branch.as_deref())
                    .map_err(|_| {
                        forge_work::publication::publication_clients::PublicationError::new(
                            "main_quarantine_unavailable",
                        )
                    })?;
                if open.is_some_and(|defect| {
                    defect.required_order
                        == forge_work::branch_guardian::VerificationOrder::RcExternalBrowserE2e
                }) {
                    return Err(
                        forge_work::publication::publication_clients::PublicationError::new(
                            "main_quarantined",
                        ),
                    );
                }
                Ok(())
            })),
        };
        let merge_store: Arc<dyn MergeStorePort> = delivery_store.clone();
        Some(MergeWorker {
            config: config.clone(),
            store: merge_store,
            provider: Box::new(provider),
            source_sync: Box::new(VerifiedSourceSyncProvider {
                config: config.clone(),
                git: make_git(config, (deps.make_executor)(), None),
            }),
            stop: Arc::clone(&stop),
            native_ci: native_shared.as_ref().map(|shared| {
                Box::new(shared.clone())
                    as Box<dyn forge_work::publication::merge::MergeNativeCiPort>
            }),
            repair_sources: repair_for_merge,
            branch_provider: make_branch_provider(config, &deps.sessions)?
                .map(|provider| Box::new(provider) as Box<dyn MergeBranchPort>),
        })
    } else {
        None
    };

    let mut post_merge = None;
    let mut source_observer = None;
    let mut release = None;
    if config.post_merge_enabled {
        crate::boot::main_verification::require_main_verification(config, &delivery_store)?;
        let provider = PostMergeProviderFactory {
            config: config.clone(),
        }
        .create((deps.make_executor)(), Arc::clone(&deps.git_port))
        .map_err(provider_string)?;
        if config.source_observation_enabled {
            let delivery = PostMergeProviderFactory {
                config: config.clone(),
            }
            .create((deps.make_executor)(), Arc::clone(&deps.git_port))
            .map_err(provider_string)?
            .delivery;
            source_observer = Some(SourceObserver::new(
                config.clone(),
                Box::new(PgDeliveryWorkers::with_sessions(deps.sessions.clone())),
                delivery,
            )?);
        }
        let stage_evidence = StageEvidenceContext {
            results_root: Some(provider.delivery.config.results_root.clone()),
            job_name: provider.delivery.config.jenkins_job.clone(),
            port: Box::new(PgDeliveryWorkers::with_sessions(deps.sessions.clone())),
        };
        post_merge = Some(crate::boot::main_verification::build_main_verification(
            config,
            delivery_store.clone(),
            Box::new(provider),
            Some(stage_evidence),
            Arc::clone(&stop),
        )?);
    }
    if config.release_enabled {
        let actor = RootActorPort::new(
            config
                .release_actor_sha256
                .as_deref()
                .expect("validated when release is enabled"),
        )?;
        let provider = create_release_provider(config, Box::new(actor))?;
        let release_store: Arc<dyn DeliveryStorePort> = delivery_store.clone();
        let mut worker = ReleaseWorker::new(config.clone(), release_store, Box::new(provider))?;
        worker.stop = Arc::clone(&stop);
        release = Some(worker);
    }

    let mut worker = PublicationWorker::new(
        config.clone(),
        store,
        Box::new(snapshots),
        git,
        worker_checks,
        pulls,
        make_candidates(config, &deps)?,
    );
    worker.reviewer = Some(reviewer);
    worker.merger = merger;
    worker.native_ci = native_shared;
    worker.post_merge = post_merge;
    worker.source_observer = source_observer;
    worker.release = release;
    worker.branch_provider = make_branch_provider(config, &deps.sessions)?
        .map(|provider| Box::new(provider) as Box<dyn BranchProviderObject>);
    worker.stop = stop;
    worker.refresh_automation();
    Ok(worker)
}
