//! Production composition for the publication worker host
//! (work_publication.py's PublicationWorkerFactory and
//! default_store_factory).
//!
//! Python's factory shares single objects (store facade, git,
//! candidates, native verification, branch provider) between the
//! worker and its sub-workers. The Rust ports are stateless
//! handles over the same durable state (PostgreSQL rows, durable
//! files, the identity store), so the composition builds one
//! handle per consumer over the same configuration — with the one
//! exception of the native verification, whose in-memory
//! accounting is shared through SharedNativeCi exactly as Python
//! shares it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use forge_core::provider::Factory;
use serde_json::{json, Value};

use forge_ci_common::config::load_jenkins_config;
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

use forge_work::publication::artifact_source::{
    CallableGitExecutor, GitArtifactGitPort, SourceLimits,
};
use forge_work::publication::delivery_ops::{
    create_release_provider, RootActorPort, SourceObserver,
};
use forge_work::publication::delivery_stores::{DeliveryStorePort, MergeStorePort};
use forge_work::publication::delivery_worker::ReleaseWorker;
use forge_work::publication::durable_files::{effective_uid, read_private};
use forge_work::publication::external_identity::GitArtifactsProvider;
use forge_work::publication::hosted_checks::GitHubHostedChecksProvider;
use forge_work::publication::jenkins_lifecycle::IntentDrain;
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
use forge_work::publication::publication_clients::ProviderError;
use forge_work::publication::publication_clients::{
    CodingWorkspacesAdapter, CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider,
    ProcessCommandExecutor, PublicationBranchPort, SharedSnapshots, WorkspaceSnapshotProvider,
};
use forge_work::publication::publication_config::PublicationConfig;
use forge_work::publication::source_revision::VerifiedSourceSyncProvider;
use forge_work::publication::trusted_delivery::{DeliveryConfig, JenkinsObserverPort};
use forge_work::publication::trusted_delivery_provider::DeliveryProviderFactory;

use crate::boot::{compose_ci_events_with, DatabaseSessionFactory, SharedCiObserver};
use crate::config::PgConfig;
use crate::delivery_workers_adapter::PgDeliveryWorkers;
use crate::external_delivery_adapter::PgBranchProvider;
use crate::publication_store_adapter::{
    PgNativeCiStore, PgPublicationStore, RetryingPublicationListener,
};
use crate::review_store::PgReviewStore;
use crate::worker_composition::pg_config_for;

type FactoryResult<T> = Result<T, String>;
pub type ExecutorFactory = Arc<dyn Fn() -> Box<dyn CommandExecutor> + Send + Sync>;
pub type SupervisorFactory =
    Arc<dyn Fn(&WorkerConfig) -> FactoryResult<Box<dyn SupervisorPort + Send>> + Send + Sync>;
pub type ListenerFactory = Arc<
    dyn Fn(&PgConfig) -> Box<dyn forge_work::publication::publication::PublicationListenerPort>
        + Send
        + Sync,
>;

/// Injected I/O and store seams for [`create_publication_worker_with`].
#[derive(Clone)]
pub struct PublicationCompositionDeps {
    pub sessions: DatabaseSessionFactory,
    pub make_executor: ExecutorFactory,
    pub make_supervisor: SupervisorFactory,
    pub git_port: Arc<dyn GitArtifactGitPort + Send + Sync>,
    pub make_listener: ListenerFactory,
}

impl PublicationCompositionDeps {
    /// Production dependencies rooted at native PostgreSQL, `ProcessCommandExecutor`,
    /// and `SystemdSupervisor`.
    pub fn production(pg: PgConfig) -> Self {
        Self {
            sessions: DatabaseSessionFactory::new(pg),
            make_executor: Arc::new(executor),
            make_supervisor: Arc::new(supervisor),
            git_port: git_port(),
            make_listener: Arc::new(|cfg| Box::new(RetryingPublicationListener::new(cfg.clone()))),
        }
    }
}

fn executor() -> Box<dyn CommandExecutor> {
    Box::new(ProcessCommandExecutor::default())
}

pub(super) fn provider_string(error: ProviderError) -> String {
    match error {
        ProviderError::Publication(publication) => publication.to_string(),
        ProviderError::Other(message) => message,
        ProviderError::SourceArtifacts(error) => error.code,
    }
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

fn supervisor(worker: &WorkerConfig) -> FactoryResult<Box<dyn SupervisorPort + Send>> {
    let caches = configured_consumer_caches(worker).map_err(|error| error.to_string())?;
    Ok(Box::new(SharedSupervisor(Mutex::new(
        SystemdSupervisor::new(
            worker.clone(),
            Box::new(SystemCommandPort),
            Some(Box::new(caches)),
        ),
    ))))
}

/// Execute a bounded git query through any universal process `IoClient` using
/// studio-grade `GitPolicy` and an explicit caller timeout bound.
pub fn git_bytes_timeout_with<P>(
    client: &P,
    repo: &Path,
    args: &[&str],
    timeout_seconds: f64,
) -> Result<Vec<u8>, String>
where
    P: forge_core::io_client::IoClient<
            Request = forge_clients::process::ProcessRequest,
            Response = forge_clients::process::ProcessResponse,
            Error = forge_clients::process::ProcessError,
        > + Clone,
{
    let secs = if timeout_seconds.is_finite() {
        timeout_seconds.max(0.1)
    } else {
        0.1
    };
    let git = forge_clients::git::GitClient::with_default_policy(client.clone());
    git.run_bytes_with_timeout(repo, args, Duration::from_secs_f64(secs))
        .map_err(|err| match err {
            forge_clients::git::GitError::Process(
                forge_clients::process::ProcessError::TimedOut { .. },
            ) => "git timed out".to_string(),
            forge_clients::git::GitError::NonZero { status, stderr, .. } => {
                format!("git exited with {status}: {stderr}")
            }
            other => other.to_string(),
        })
}

/// Execute a bounded git query through the core process facade using
/// studio-grade `GitPolicy` and an explicit caller timeout bound.
pub fn git_bytes_timeout_with_facade(
    facade: &forge_clients::boot::FacadeProvider,
    repo: &Path,
    args: &[&str],
    timeout_seconds: f64,
) -> Result<Vec<u8>, String> {
    let client = facade.process().map_err(|err| err.to_string())?;
    let shared = forge_clients::process::SharedProcessIo::new(Arc::clone(client.raw()));
    git_bytes_timeout_with(&shared, repo, args, timeout_seconds)
}

/// Bounded git for the artifact/delivery ports (the host's
/// _git with an explicit timeout) via `forge_clients::git::GitClient`.
fn git_bytes_timeout(repo: &Path, args: &[&str], timeout_seconds: f64) -> Result<Vec<u8>, String> {
    git_bytes_timeout_with(
        &forge_clients::process::SystemProcessClient::new(forge_clients::process::Config::default()),
        repo,
        args,
        timeout_seconds,
    )
}

fn git_port() -> Arc<dyn GitArtifactGitPort + Send + Sync> {
    Arc::new(CallableGitExecutor {
        execute: |repo: &Path, args: &[&str], timeout: f64| git_bytes_timeout(repo, args, timeout),
    })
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

/// The factory constructor's frozen-selection checks
/// (PublicationWorkerFactory.__init__).
fn validate_factory_selection(
    config: &PublicationConfig,
    observer_present: bool,
) -> FactoryResult<()> {
    // NativeIdentityConfig construction validates the selection.
    let _ = NativeIdentityConfig::new(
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
    if observer_present && config.hosted_provider != "jenkins" {
        return Err("A Jenkins observer requires a selected Jenkins delivery consumer".to_string());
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
    let digest_ok = config
        .release_actor_sha256
        .as_deref()
        .is_some_and(|digest| {
            digest.len() == 64
                && digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        });
    if config.source_observation_interval_seconds != 60
        || (config.release_enabled
            && !(config.repositories.len() == 1 && config.repositories.contains_key("homelab")))
        || (config.release_enabled && !digest_ok)
        || (!config.release_enabled && config.release_actor_sha256.is_some())
    {
        return Err("Invalid frozen delivery capability configuration".to_string());
    }
    Ok(())
}

/// default_store_factory's handle set plus the factory's create():
/// build the fully composed publication worker.
pub fn create_publication_worker(
    config: &PublicationConfig,
    stop: Arc<AtomicBool>,
    observer: Option<Box<dyn JenkinsObserverPort>>,
) -> FactoryResult<PublicationWorker> {
    let pg = pg_config_for(&config.worker, true);
    create_publication_worker_with(
        config,
        stop,
        observer,
        PublicationCompositionDeps::production(pg),
    )
}

/// Build the publication worker with injected database sessions, executors, supervisor, and listener.
pub fn create_publication_worker_with(
    config: &PublicationConfig,
    stop: Arc<AtomicBool>,
    observer: Option<Box<dyn JenkinsObserverPort>>,
    deps: PublicationCompositionDeps,
) -> FactoryResult<PublicationWorker> {
    validate_factory_selection(config, observer.is_some())?;
    let observer = observer.map(|port| Arc::new(Mutex::new(port)));
    let selected_observer = || {
        observer.as_ref().map(|port| {
            Box::new(SharedCiObserver(Arc::clone(port))) as Box<dyn JenkinsObserverPort>
        })
    };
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

    let pg = deps.sessions.config().clone();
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
    let mut jenkins_drain: Option<IntentDrain> = None;
    let mut repair_for_review: Option<Box<dyn RepairSourcesPort>> = None;
    let mut repair_for_merge: Option<Box<dyn forge_work::publication::merge::MergeRepairPort>> =
        None;
    let reviewer_checks: Box<dyn ChecksPort>;
    let worker_checks: Box<dyn ChecksPort>;
    let reviewer_hosted: Option<Box<dyn HostedChecksPort>>;
    let reviewer_native: Option<Box<dyn NativeCiPort>>;
    let merge_hosted: Box<dyn HostedChecksPort>;

    if config.hosted_provider == "jenkins" {
        let (emitter, event_lookup, instance, drain_emitter) = match &config.jenkins_events {
            Some(_) => {
                let selected = load_jenkins_config(Some(
                    config
                        .jenkins_events
                        .as_ref()
                        .expect("checked")
                        .config_path
                        .to_string_lossy()
                        .as_ref(),
                ))?
                .ok_or_else(|| "Jenkins events configuration is unavailable".to_string())?;
                let (emitter, lookup, instance, drain) =
                    compose_ci_events_with(config, &selected, Some(deps.sessions.clone()))?;
                (Some(emitter), Some(lookup), Some(instance), Some(drain))
            }
            None => (None, None, None, None),
        };
        let options = NativeJenkinsOptions {
            client: Some(GitHubPullRequestClient::new(
                config.clone(),
                (deps.make_executor)(),
            )),
            stop: Some(Arc::clone(&stop)),
            emitter,
            event_lookup,
            jenkins_instance: instance,
            identity_provider: make_identity_provider(config, Arc::clone(&deps.git_port))?,
            branch_provider: make_branch_provider(config, &deps.sessions)?
                .map(|provider| Box::new(provider) as Box<dyn BranchProviderObject>),
            observer: selected_observer(),
            jenkins_execute: (deps.make_executor)(),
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
        if let Some(drain_emitter) = drain_emitter {
            let actions = shared.lock().delivery.config.state_root.join("actions");
            jenkins_drain = Some(IntentDrain::new(actions, drain_emitter, 2.0));
        }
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
        let provider = GitHubExactTreeMergeProvider {
            config: config.clone(),
            client: GitHubPullRequestClient::new(config.clone(), (deps.make_executor)()),
            git: make_git(config, (deps.make_executor)(), None),
            candidates: make_candidates(config, &deps)?,
            hosted: merge_hosted,
            now: Box::new(|| {
                let epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_secs_f64())
                    .unwrap_or(0.0);
                forge_work::publication::jenkins_lifecycle::iso_from_epoch(epoch)
            }),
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
        super::main_verification::require_main_verification(config, &delivery_store)?;
        let provider = PostMergeProviderFactory {
            config: config.clone(),
        }
        .create_with_observer(
            (deps.make_executor)(),
            (deps.make_executor)(),
            Arc::clone(&deps.git_port),
            selected_observer(),
        )
        .map_err(provider_string)?;
        if config.source_observation_enabled {
            let delivery_path = config
                .post_merge_jenkins_delivery_config
                .clone()
                .expect("validated when post-merge is enabled");
            let raw = read_private(&delivery_path, 65_536, Some(effective_uid()))?;
            let raw: Value = serde_json::from_slice(&raw)
                .map_err(|_| "Invalid delivery configuration".to_string())?;
            let mut selected = DeliveryConfig::parse(&raw).map_err(|error| error.to_string())?;
            selected.state_root = state_root.join("native-ci");
            let delivery = DeliveryProviderFactory {
                config: selected,
                observer: selected_observer(),
            }
            .create(
                (deps.make_executor)(),
                (deps.make_executor)(),
                Arc::clone(&deps.git_port),
            )
            .map_err(|error| error.to_string())?;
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
        post_merge = Some(super::main_verification::build_main_verification(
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
    worker.jenkins_drain = jenkins_drain;
    worker.branch_provider = make_branch_provider(config, &deps.sessions)?
        .map(|provider| Box::new(provider) as Box<dyn BranchProviderObject>);
    worker.stop = stop;
    worker.listener = Some((deps.make_listener)(&pg));
    worker.refresh_automation();
    Ok(worker)
}

/// The publication host's config loader (work_publication_config's
/// load_config + load_worker): read the publication JSON, load the
/// referenced worker config, and parse both.
pub fn load_publication_config(path: &Path) -> FactoryResult<PublicationConfig> {
    let raw =
        std::fs::read(path).map_err(|_| "Unable to load publication configuration".to_string())?;
    if raw.len() > 65_536 {
        return Err("Unable to load publication configuration".to_string());
    }
    let value: Value = serde_json::from_slice(&raw)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    let worker_path = value["worker_config"]
        .as_str()
        .ok_or_else(|| "Unable to load publication configuration".to_string())?;
    let worker_raw = std::fs::read_to_string(worker_path)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    let worker_value: Value = serde_json::from_str(&worker_raw)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    let mut worker = forge_work::worker::config::parse_config(&worker_value)
        .map_err(|_| "Unable to load publication configuration".to_string())?;
    worker.source_path = Some(PathBuf::from(worker_path));
    forge_work::publication::publication_config::parse_config(
        &value,
        &worker,
        Some(path.to_path_buf()),
    )
}

/// Compose the standalone external delivery daemon with its own configured
/// reconciler identity, the same pinned provider and the optional read observer.
pub fn external_delivery_worker(
    config: DeliveryConfig,
    observer: Option<Box<dyn JenkinsObserverPort>>,
    stop: Arc<AtomicBool>,
) -> Result<forge_work::publication::trusted_delivery_provider::ExternalDeliveryWorker, String> {
    let pg = PgConfig {
        host: config.database["host"]
            .as_str()
            .ok_or("Missing reconciler host")?
            .into(),
        port: u16::try_from(
            config.database["port"]
                .as_u64()
                .ok_or("Missing reconciler port")?,
        )
        .map_err(|_| "Invalid port")?,
        dbname: config.database["name"]
            .as_str()
            .ok_or("Missing reconciler database")?
            .into(),
        user: config.database["user"]
            .as_str()
            .ok_or("Missing reconciler role")?
            .into(),
        password: None,
        owner: config.owner.clone(),
        connect_timeout: Duration::from_secs(4),
        statement_timeout: Duration::from_secs(10),
    };
    external_delivery_worker_with(
        config,
        observer,
        stop,
        DatabaseSessionFactory::new(pg),
        executor,
        git_port(),
    )
}

/// Compose the standalone external delivery daemon with injected sessions and command/git ports.
pub fn external_delivery_worker_with<F>(
    config: DeliveryConfig,
    observer: Option<Box<dyn JenkinsObserverPort>>,
    stop: Arc<AtomicBool>,
    sessions: DatabaseSessionFactory,
    make_executor: F,
    git_port: Arc<dyn GitArtifactGitPort + Send + Sync>,
) -> Result<forge_work::publication::trusted_delivery_provider::ExternalDeliveryWorker, String>
where
    F: Fn() -> Box<dyn CommandExecutor>,
{
    use crate::external_delivery_adapter::PgExternalDeliveryStore;
    use forge_work::publication::trusted_delivery_provider::ExternalDeliveryWorker;
    let dao = PgExternalDeliveryStore::with_sessions(sessions, &config.owner)
        .map_err(|e| e.to_string())?;
    let worker_id = config.worker_id.clone();
    let delivery = DeliveryProviderFactory { config, observer }
        .create(make_executor(), make_executor(), git_port)
        .map_err(|e| e.to_string())?;
    Ok(ExternalDeliveryWorker {
        dao: std::rc::Rc::new(std::cell::RefCell::new(Box::new(dao))),
        delivery,
        worker_id,
        stop,
    })
}

#[cfg(test)]
#[path = "tests/publication_composition_observer.rs"]
mod observer_tests;
