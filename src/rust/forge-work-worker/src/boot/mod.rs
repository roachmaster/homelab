//! Standard `boot` module for `forge-work-worker`.
//!
//! Consolidates `process_exec.rs` and `registrar.rs` into the standard boot
//! surface: fixed `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` ports for process exec, workspace FS, GPU HTTP, and
//! Grok transport, 2-stage recipes, effect-free `register` / `register_with`,
//! and `boot::memory` in-memory doubles.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::error::WorkerError;
use crate::ports_runtime::{ProcessCommandPort, ProcessGitRunner};
use crate::process_exec::{ProcessOutput, ProcessRequest, SystemProcessExec};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::Value;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

pub use crate::process_exec::PROCESS_EXEC_BINDING;

pub const GROUP_ID: &str = "forge.work_worker";
pub const RUNTIME_BINDING: &str = "forge.work_worker.runtime";
pub const WORKER_BINDING: &str = "forge.work_worker.worker";
pub const WORKSPACE_FS_BINDING: &str = "forge.work_worker.workspace_fs";
pub const GPU_HTTP_BINDING: &str = "forge.work_worker.gpu_http";
pub const GROK_TRANSPORT_BINDING: &str = "forge.work_worker.grok_transport";

/// Upstream worker store binding owned by `forge-work-worker` and provided by
/// `forge-postgres` (or `boot::memory` in tests).
pub const STORE_BINDING: &str = "forge.work_worker.store";

/// Upstream usage collector binding provided by `forge-usage` (or `boot::memory`).
pub const USAGE_COLLECTOR_BINDING: &str = forge_usage::boot::COLLECTOR_BINDING;

/// Prepared workspace filesystem operation covering workspace, sessions, progress, and cooldown state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceFsRequest {
    ReadBytes(PathBuf),
    WriteBytes { path: PathBuf, bytes: Vec<u8> },
    Exists(PathBuf),
}

/// Typed outcome from a `WorkspaceFsRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspaceFsResponse {
    Bytes(Vec<u8>),
    Written,
    Exists(bool),
}

/// Production filesystem `IoClient` rooted at the validated worker workspace root.
#[derive(Clone, Debug)]
pub struct SystemWorkspaceFs {
    root: PathBuf,
}

impl SystemWorkspaceFs {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }
}

impl IoClient for SystemWorkspaceFs {
    type Request = WorkspaceFsRequest;
    type Response = WorkspaceFsResponse;
    type Error = WorkerError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            WorkspaceFsRequest::ReadBytes(path) => std::fs::read(&path)
                .map(WorkspaceFsResponse::Bytes)
                .map_err(|err| WorkerError::Protocol(format!("read {}: {err}", path.display()))),
            WorkspaceFsRequest::WriteBytes { path, bytes } => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| {
                        WorkerError::Protocol(format!("mkdir {}: {err}", parent.display()))
                    })?;
                }
                std::fs::write(&path, bytes)
                    .map(|()| WorkspaceFsResponse::Written)
                    .map_err(|err| {
                        WorkerError::Protocol(format!("write {}: {err}", path.display()))
                    })
            }
            WorkspaceFsRequest::Exists(path) => Ok(WorkspaceFsResponse::Exists(path.exists())),
        }
    }
}

/// Prepared GPU HTTP transport request for `gpu.rs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuHttpRequest {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

/// Typed GPU HTTP transport response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GpuHttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Prepared Grok ACP/CLI transport request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrokTransportRequest {
    pub prompt: String,
    pub timeout_secs: u64,
}

/// Typed Grok transport response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrokTransportResponse {
    pub output: String,
}

/// Prepared worker-store request over the `IoClient` boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkerStoreRequest {
    Ping,
    Claim { worker_id: String },
    Checkpoint { lease_id: String, summary: String },
}

/// Typed worker-store response over the `IoClient` boundary.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkerStoreResponse {
    Ready,
    Claimed(Option<Value>),
    Checkpointed,
}

/// Pure startup configuration for `forge-work-worker`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub workspace_root: PathBuf,
    pub git_timeout_secs: u64,
    pub gpu_endpoint: Option<String>,
    pub grok_timeout_secs: u64,
    pub require_usage_collector: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            workspace_root: PathBuf::from("/var/lib/forge/workspaces"),
            git_timeout_secs: 60,
            gpu_endpoint: None,
            grok_timeout_secs: 120,
            require_usage_collector: true,
        }
    }
}

impl Config {
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
            ..Self::default()
        }
    }

    /// Pure configuration validation without filesystem, env, or network I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        if !self.workspace_root.is_absolute()
            || self.workspace_root.as_os_str().is_empty()
            || self
                .workspace_root
                .components()
                .any(|c| c == Component::ParentDir)
        {
            return Err(BootError::Configuration(
                "workspace_root must be an absolute path without parent segments".into(),
            ));
        }
        if !(1..=600).contains(&self.git_timeout_secs) {
            return Err(BootError::Configuration(
                "git_timeout_secs must be within 1..=600".into(),
            ));
        }
        if !(1..=3600).contains(&self.grok_timeout_secs) {
            return Err(BootError::Configuration(
                "grok_timeout_secs must be within 1..=3600".into(),
            ));
        }
        if let Some(url) = &self.gpu_endpoint {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(BootError::Configuration(
                    "gpu_endpoint must start with http:// or https://".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Typed startup failure preserving configuration, registration, and construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "work-worker configuration error: {msg}"),
            Self::Registration(err) => write!(f, "work-worker registration error: {err}"),
            Self::Construction(msg) => write!(f, "work-worker construction error: {msg}"),
        }
    }
}

impl Error for BootError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) => None,
        }
    }
}

/// Repeatable `Factory` for `SystemProcessExec`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessExecFactory;

impl Factory<SystemProcessExec> for ProcessExecFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemProcessExec, Self::Error> {
        Ok(SystemProcessExec)
    }
}

/// Repeatable `Factory` for `SystemWorkspaceFs`.
///
/// Verifies `workspace_root` exists as a non-symlink directory only at `create()`.
#[derive(Clone, Debug)]
pub struct WorkspaceFsFactory {
    root: PathBuf,
}

impl Factory<SystemWorkspaceFs> for WorkspaceFsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemWorkspaceFs, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.root).map_err(|err| {
            BootError::Construction(format!(
                "workspace_root {} unavailable: {err}",
                self.root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "workspace_root {} must be a real directory",
                self.root.display()
            )));
        }
        Ok(SystemWorkspaceFs::new(self.root.clone()))
    }
}

/// Bound worker runtime handle combining process execution and workspace FS.
#[derive(Clone, Debug)]
pub struct WorkerRuntime<C, F> {
    pub process_exec: C,
    pub workspace_fs: F,
    pub git_timeout_secs: u64,
}

impl<C, F> WorkerRuntime<C, F>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError> + Clone,
{
    pub fn git_runner(&self) -> ProcessGitRunner<C> {
        ProcessGitRunner::new(self.process_exec.clone(), self.git_timeout_secs)
    }

    pub fn command_port(&self) -> ProcessCommandPort<C> {
        ProcessCommandPort::new(self.process_exec.clone())
    }
}

/// 2-stage recipe for `WorkerRuntime<C, F>`; bound post-freeze to process exec and workspace FS.
#[derive(Clone, Copy, Debug)]
pub struct RuntimeRecipe {
    git_timeout_secs: u64,
}

impl RuntimeRecipe {
    pub fn bind<C, F>(self, process_exec: C, workspace_fs: F) -> RuntimeFactory<C, F>
    where
        C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError>
            + Clone,
        F: IoClient<
                Request = WorkspaceFsRequest,
                Response = WorkspaceFsResponse,
                Error = WorkerError,
            > + Clone,
    {
        RuntimeFactory {
            process_exec,
            workspace_fs,
            git_timeout_secs: self.git_timeout_secs,
        }
    }
}

/// Repeatable `Factory` producing `WorkerRuntime<C, F>`.
#[derive(Clone, Debug)]
pub struct RuntimeFactory<C, F> {
    process_exec: C,
    workspace_fs: F,
    git_timeout_secs: u64,
}

impl<C, F> Factory<WorkerRuntime<C, F>> for RuntimeFactory<C, F>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError> + Clone,
    F: IoClient<Request = WorkspaceFsRequest, Response = WorkspaceFsResponse, Error = WorkerError>
        + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<WorkerRuntime<C, F>, Self::Error> {
        Ok(WorkerRuntime {
            process_exec: self.process_exec.clone(),
            workspace_fs: self.workspace_fs.clone(),
            git_timeout_secs: self.git_timeout_secs,
        })
    }
}

/// Bound worker handle uniting the upstream store `IoClient` and validated settings.
#[derive(Clone, Debug)]
pub struct WorkerHandle<S> {
    pub store: S,
    pub gpu_endpoint: Option<String>,
    pub grok_timeout_secs: u64,
}

/// 2-stage recipe for `WorkerHandle<S>`; bound post-freeze to the upstream store `IoClient`.
#[derive(Clone, Debug)]
pub struct WorkerRecipe {
    gpu_endpoint: Option<String>,
    grok_timeout_secs: u64,
}

impl WorkerRecipe {
    pub fn bind<S>(self, store: S) -> WorkerHandleFactory<S>
    where
        S: IoClient<
                Request = WorkerStoreRequest,
                Response = WorkerStoreResponse,
                Error = WorkerError,
            > + Clone,
    {
        WorkerHandleFactory {
            store,
            gpu_endpoint: self.gpu_endpoint,
            grok_timeout_secs: self.grok_timeout_secs,
        }
    }
}

/// Repeatable `Factory` producing `WorkerHandle<S>` after verifying store readiness.
#[derive(Clone, Debug)]
pub struct WorkerHandleFactory<S> {
    store: S,
    gpu_endpoint: Option<String>,
    grok_timeout_secs: u64,
}

impl<S> Factory<WorkerHandle<S>> for WorkerHandleFactory<S>
where
    S: IoClient<Request = WorkerStoreRequest, Response = WorkerStoreResponse, Error = WorkerError>
        + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<WorkerHandle<S>, Self::Error> {
        self.store
            .execute(WorkerStoreRequest::Ping)
            .map_err(|err| BootError::Construction(format!("{err:?}")))?;
        Ok(WorkerHandle {
            store: self.store.clone(),
            gpu_endpoint: self.gpu_endpoint.clone(),
            grok_timeout_secs: self.grok_timeout_secs,
        })
    }
}

/// Generic repeatable `Factory` for caller-injected `IoClient` doubles.
#[derive(Clone, Debug)]
pub struct InjectedFactory<T> {
    value: T,
}

impl<T: Clone> Factory<T> for InjectedFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.value.clone())
    }
}

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub process_exec: ProcessExecFactory,
    pub workspace_fs: WorkspaceFsFactory,
    pub runtime: RuntimeRecipe,
    pub worker: WorkerRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>`.
#[derive(Clone, Debug)]
pub struct GenericFactories<C, F, S> {
    pub process_exec: InjectedFactory<C>,
    pub workspace_fs: InjectedFactory<F>,
    pub runtime: RuntimeFactory<C, F>,
    pub worker: WorkerHandleFactory<S>,
}

/// Effect-free production registrar for `forge-work-worker`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let requires: &[&str] = if config.require_usage_collector {
        &[STORE_BINDING, USAGE_COLLECTOR_BINDING]
    } else {
        &[STORE_BINDING]
    };
    PreparedGroup::new(
        GROUP_ID,
        &[
            PROCESS_EXEC_BINDING,
            WORKSPACE_FS_BINDING,
            RUNTIME_BINDING,
            WORKER_BINDING,
            GPU_HTTP_BINDING,
            GROK_TRANSPORT_BINDING,
        ],
        requires,
        Factories {
            process_exec: ProcessExecFactory,
            workspace_fs: WorkspaceFsFactory {
                root: config.workspace_root,
            },
            runtime: RuntimeRecipe {
                git_timeout_secs: config.git_timeout_secs,
            },
            worker: WorkerRecipe {
                gpu_endpoint: config.gpu_endpoint,
                grok_timeout_secs: config.grok_timeout_secs,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected process, FS, and store doubles.
pub fn register_with<C, F, S>(
    config: Config,
    process_exec: C,
    workspace_fs: F,
    store: S,
) -> Result<PreparedGroup<GenericFactories<C, F, S>>, BootError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError> + Clone,
    F: IoClient<Request = WorkspaceFsRequest, Response = WorkspaceFsResponse, Error = WorkerError>
        + Clone,
    S: IoClient<Request = WorkerStoreRequest, Response = WorkerStoreResponse, Error = WorkerError>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            PROCESS_EXEC_BINDING,
            WORKSPACE_FS_BINDING,
            RUNTIME_BINDING,
            WORKER_BINDING,
            GPU_HTTP_BINDING,
            GROK_TRANSPORT_BINDING,
        ],
        &[],
        GenericFactories {
            process_exec: InjectedFactory {
                value: process_exec.clone(),
            },
            workspace_fs: InjectedFactory {
                value: workspace_fs.clone(),
            },
            runtime: RuntimeFactory {
                process_exec,
                workspace_fs,
                git_timeout_secs: config.git_timeout_secs,
            },
            worker: WorkerHandleFactory {
                store,
                gpu_endpoint: config.gpu_endpoint,
                grok_timeout_secs: config.grok_timeout_secs,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{FakeProcessExec, FakeStore, FakeWorkspaceFs, MemorySeed};
    use crate::ports_runtime::GitRunner;
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use serde_json::json;
    use std::path::Path;

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config::new("relative/workspaces");
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config::new("/nonexistent/forge-work-worker-boot-test");
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .register(group)
            .unwrap()
            .freeze()
            .unwrap();
        let (((), _up), f) = frozen.into_factories();
        assert!(matches!(
            f.workspace_fs.create(),
            Err(BootError::Construction(_))
        ));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .register(register(Config::default()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(Config::default()).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 2);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.work_worker.conflict", &[WORKER_BINDING], &[], ())
                    .unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: WORKER_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 2);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let missing = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing store/usage bindings fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
        ));

        let misordered = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered upstream group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let exec = FakeProcessExec::ok(0, b"deadbeef\n", b"");
        let fs = FakeWorkspaceFs::new();
        let store = FakeStore::new();
        store.push_lease(json!({"lease_id": "lease-1"}));

        let frozen = Registry::new()
            .register(register_with(Config::default(), exec, fs, store).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();

        let rt_prov = Singleton::new(f.runtime.create().unwrap());
        let rt = rt_prov.acquire().unwrap();
        let mut git = rt.git_runner();
        assert_eq!(
            git.git(Path::new("/tmp/repo"), &["rev-parse", "HEAD"])
                .unwrap(),
            "deadbeef\n"
        );
        rt.workspace_fs
            .execute(WorkspaceFsRequest::WriteBytes {
                path: PathBuf::from("/var/lib/forge/workspaces/note.txt"),
                bytes: b"ready".to_vec(),
            })
            .unwrap();

        let worker_prov = Transient::new(f.worker);
        let worker = worker_prov.acquire().unwrap();
        let claimed = worker
            .store
            .execute(WorkerStoreRequest::Claim {
                worker_id: "w-1".into(),
            })
            .unwrap();
        assert!(matches!(claimed, WorkerStoreResponse::Claimed(Some(_))));
    }
}
