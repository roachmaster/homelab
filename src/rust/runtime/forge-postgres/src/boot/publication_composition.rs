//! External delivery composition and shared publication configuration and Git ports.

#[path = "native_publication.rs"]
mod native_publication;
pub use native_publication::create_publication_worker;
#[cfg(test)]
pub(super) use native_publication::{
    create_publication_worker_with, supervisor, PublicationCompositionDeps,
};

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use forge_work::publication::artifact_source::{CallableGitExecutor, GitArtifactGitPort};
use forge_work::publication::publication_clients::{
    CommandExecutor, ProcessCommandExecutor, ProviderError,
};
use forge_work::publication::publication_config::PublicationConfig;
use forge_work::publication::trusted_delivery::DeliveryConfig;
use forge_work::publication::trusted_delivery_provider::{
    DeliveryProviderFactory, ExternalDeliveryWorker,
};

use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::external_delivery_adapter::PgExternalDeliveryStore;

type FactoryResult<T> = Result<T, String>;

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

/// Read a publication JSON file and its referenced worker configuration.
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

/// Compose the standalone external delivery daemon backed by `forge-ci-service`.
pub fn external_delivery_worker(
    config: DeliveryConfig,
    stop: Arc<AtomicBool>,
) -> Result<ExternalDeliveryWorker, String> {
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
        stop,
        DatabaseSessionFactory::new(pg),
        executor,
        git_port(),
    )
}

/// Compose the standalone external delivery daemon with injected sessions and command/git ports.
pub fn external_delivery_worker_with<F>(
    config: DeliveryConfig,
    stop: Arc<AtomicBool>,
    sessions: DatabaseSessionFactory,
    make_executor: F,
    git_port: Arc<dyn GitArtifactGitPort + Send + Sync>,
) -> Result<ExternalDeliveryWorker, String>
where
    F: Fn() -> Box<dyn CommandExecutor>,
{
    let defects = crate::PgDefectDlqStore::with_transactions(
        config.owner.clone(),
        Arc::new(sessions.clone()),
    );
    let dao = PgExternalDeliveryStore::with_sessions(sessions, &config.owner)
        .map_err(|e| e.to_string())?;
    let worker_id = config.worker_id.clone();
    let mut delivery = DeliveryProviderFactory { config }
        .create(make_executor(), git_port)
        .map_err(|e| e.to_string())?;
    delivery.set_main_defect_check(move |project, branch| {
        defects
            .open_defect(project, branch)
            .map(|defect| {
                defect.is_some_and(|defect| {
                    defect.required_order
                        == forge_work::branch_guardian::VerificationOrder::RcExternalBrowserE2e
                })
            })
            .map_err(|_| {
                forge_work::publication::trusted_delivery::DeliveryError::Unavailable(
                    "Main quarantine ledger is unavailable".into(),
                )
            })
    });
    Ok(ExternalDeliveryWorker {
        dao: std::rc::Rc::new(std::cell::RefCell::new(Box::new(dao))),
        delivery,
        worker_id,
        stop,
    })
}
