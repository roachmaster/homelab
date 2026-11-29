//! Production composition for the coding worker host (work_worker.py's
//! default_store_factory and the default context factories).
//!
//! Connections are direct through this adapter: the Python proxy
//! switch was retired with the S2 config (database.proxy is rejected
//! at parse). Connection arguments mirror the Python
//! connection_arguments: socket host, connect_timeout 4s,
//! statement_timeout 10s, lock_timeout 4s (the session applies the
//! statement timeout; lock timeout rides the session options).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use forge_usage::collector::UsagePollStore;
use forge_work_worker::config::WorkerConfig;
use forge_work_worker::error::WorkerError;
use forge_work_worker::ports_runtime::CommandGitRunner;
use forge_work_worker::ports_worker::{ExternalContextPort, PeerContextPort, ReviewContextPort};
use forge_work_worker::worker::StoreHandles;

use crate::client::PgSession;
use crate::config::PgConfig;
use crate::context_providers::{BuildContextProvider, PeerContextProvider, ReviewContextProvider};
use crate::error::AdapterError;
use crate::external_context::{ExternalContextProvider, ExternalGitPort};
use crate::reconciler::ReconcilerApi;
use crate::usage_store_adapter::PgUsagePollStore;
use crate::worker::WorkerApi;

/// Read one entry from a libpq passfile (host:port:database:user:
/// password, `*` wildcards, backslash escapes).
pub(crate) fn passfile_password(
    path: &Path,
    host: &str,
    port: u16,
    database: &str,
    user: &str,
) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut chars = line.chars();
        while let Some(character) = chars.next() {
            match character {
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                ':' => {
                    fields.push(std::mem::take(&mut current));
                }
                _ => current.push(character),
            }
        }
        fields.push(current);
        if fields.len() != 5 {
            continue;
        }
        let matches = |field: &str, expected: &str| field == "*" || field == expected;
        if matches(&fields[0], host)
            && matches(&fields[1], &port.to_string())
            && matches(&fields[2], database)
            && matches(&fields[3], user)
        {
            return Some(fields[4].clone());
        }
    }
    None
}

/// The PgConfig for one database role (worker or reconciler).
pub fn pg_config_for(config: &WorkerConfig, reconciler: bool) -> PgConfig {
    let database = &config.database;
    let user = if reconciler {
        database.reconciler_user.clone()
    } else {
        database.user.clone()
    };
    let host = database.host.to_string_lossy().into_owned();
    let password = database
        .passfile
        .as_deref()
        .and_then(|path| passfile_password(path, &host, database.port, &database.name, &user));
    PgConfig {
        host,
        port: database.port,
        dbname: database.name.clone(),
        user,
        password,
        owner: config.owner.clone(),
        connect_timeout: Duration::from_secs(4),
        statement_timeout: Duration::from_secs(10),
    }
}

fn session(config: &WorkerConfig, reconciler: bool) -> Result<PgSession, AdapterError> {
    PgSession::connect(pg_config_for(config, reconciler))
}

fn worker_api(config: &WorkerConfig) -> Result<WorkerApi, WorkerError> {
    Ok(WorkerApi::new(
        session(config, false).map_err(crate::worker_adapter::map_err)?,
    ))
}

/// default_store_factory: separate handles over the same connect
/// factory (the Python facade opens a connection per call).
pub fn coding_store_handles(config: &WorkerConfig) -> Result<StoreHandles, WorkerError> {
    Ok(StoreHandles {
        worker: Box::new(worker_api(config)?),
        renew: Box::new(worker_api(config)?),
        progress: Box::new(worker_api(config)?),
        contexts: Box::new(worker_api(config)?),
        reconciler: Box::new(ReconcilerApi::new(
            session(config, true).map_err(crate::worker_adapter::map_err)?,
        )),
    })
}

/// The default review context factory (ReviewContextProvider with a
/// BuildContextProvider when a build results root is configured).
pub fn coding_review_contexts(config: &WorkerConfig) -> Option<Box<dyn ReviewContextPort>> {
    let api = worker_api(config).ok()?;
    let build_provider = config.build_results_root.as_ref().map(|root| {
        BuildContextProvider::new(
            // A second handle for the build provider, as in Python
            // where both share the one store facade.
            worker_api(config)
                .unwrap_or_else(|_| WorkerApi::new(session(config, false).expect("session"))),
            &config.state_root,
            root,
        )
    });
    Some(Box::new(ReviewContextProvider::new(
        api,
        build_provider,
        Box::new(CommandGitRunner::default()),
    )))
}

/// The default peer context factory.
pub fn coding_peer_contexts(config: &WorkerConfig) -> Option<Box<dyn PeerContextPort>> {
    let api = worker_api(config).ok()?;
    let source = crate::candidate_source::PeerCandidateSource {
        state_root: config.state_root.clone(),
        projects: config.projects.clone(),
        git: Box::new(CommandGitRunner::default()),
    };
    Some(Box::new(PeerContextProvider::new(
        api,
        Some(source),
        Box::new(CommandGitRunner::default()),
    )))
}

/// Bounded workspace git for the external context (work_worker.py's
/// _workspace_git with the default_external_context_factory's 40s
/// bound) over `forge-process`'s hardened `GitClient`.
pub struct WorkspaceGit<P = forge_process::SystemProcessClient> {
    git: forge_process::GitClient<P>,
}

impl Default for WorkspaceGit<forge_process::SystemProcessClient> {
    fn default() -> Self {
        Self::new(forge_process::SystemProcessClient::default())
    }
}

impl<P> WorkspaceGit<P> {
    pub fn new(client: P) -> Self {
        Self {
            git: forge_process::GitClient::with_default_policy(client),
        }
    }
}

impl<P> ExternalGitPort for WorkspaceGit<P>
where
    P: forge_core::io_client::IoClient<
            Request = forge_process::ProcessRequest,
            Response = forge_process::ProcessResponse,
            Error = forge_process::ProcessError,
        > + Send
        + Sync,
{
    fn git_bytes(&mut self, repo: &Path, args: &[&str]) -> Result<Vec<u8>, WorkerError> {
        self.git.run_bytes(repo, args).map_err(|err| match err {
            forge_process::GitError::Process(forge_process::ProcessError::TimedOut { .. }) => {
                WorkerError::protocol("git timed out".to_string())
            }
            forge_process::GitError::NonZero { status, stderr, .. } => {
                WorkerError::protocol(format!("git exited with {status}: {stderr}"))
            }
            other => WorkerError::protocol(other.to_string()),
        })
    }
}

/// The default external context factory. Recorded divergence: the
/// artifact port is None — Python's default supplies a
/// GitArtifactProviderFactory product; the Rust provider fails
/// closed on the path that needs artifacts until an artifact-id
/// adapter over publication's GitArtifactSource is designed.
pub fn coding_external_contexts(config: &WorkerConfig) -> Option<Box<dyn ExternalContextPort>> {
    let api = worker_api(config).ok()?;
    Some(Box::new(ExternalContextProvider::new(
        api,
        Box::new(WorkspaceGit::default()),
        None,
    )))
}

/// The usage poll store the collector factory composes over.
pub fn coding_usage_poll_store(config: &WorkerConfig) -> Arc<dyn UsagePollStore> {
    Arc::new(PgUsagePollStore::new(pg_config_for(config, false)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_process::boot::memory::MemoryProcessClient;
    use forge_process::{EnvPolicy, ExitStatus, StdioPolicy, TeardownPolicy, TimeoutPolicy};

    #[test]
    fn workspace_git_pins_studio_git_policy_and_maps_outcomes() {
        let double = MemoryProcessClient::new();
        double.push_exit(0, b"blob-bytes", b"");
        double.push_exit(128, b"", b"fatal: bad revision");
        double.push_timeout(Duration::from_secs(40), true);

        let mut git = WorkspaceGit::new(double.clone());
        let ok = git
            .git_bytes(Path::new("/repo"), &["cat-file", "-p", "HEAD"])
            .unwrap();
        assert_eq!(ok, b"blob-bytes");

        let nz = git.git_bytes(Path::new("/repo"), &["status"]).unwrap_err();
        assert!(nz.to_string().contains("exited with"));

        let timed = git.git_bytes(Path::new("/repo"), &["log"]).unwrap_err();
        assert!(timed.to_string().contains("git timed out"));

        let recorded = double.recorded_requests();
        assert_eq!(recorded.len(), 3);
        assert_eq!(
            recorded[0].timeout,
            TimeoutPolicy::Bounded(Duration::from_secs(40))
        );
        assert_eq!(
            recorded[0].teardown,
            TeardownPolicy::ProcessGroup {
                grace: Duration::from_secs(2),
                kill_wait: Duration::from_secs(2),
            }
        );
        assert!(matches!(
            recorded[0].stdio,
            StdioPolicy::Capture {
                max_stdout: Some(16_777_216),
                max_stderr: Some(1_048_576),
                discard_stderr: false,
            }
        ));
        match &recorded[0].env {
            EnvPolicy::Cleared { set, .. } => {
                assert_eq!(set.get("PATH").map(String::as_str), Some("/usr/bin"));
                assert_eq!(
                    set.get("GIT_TERMINAL_PROMPT").map(String::as_str),
                    Some("0")
                );
            }
            other => panic!("expected cleared env, got {other:?}"),
        }
        let _ = ExitStatus::Exited(0);
    }
}
