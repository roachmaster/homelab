//! Boot-time environment selection configuration (`FacadeConfig`, `CoreMode`, `FacadeError`).

use forge_core::bootstrap::RegistrationError;
use std::error::Error;
use std::fmt;

#[cfg(all(feature = "process", any(test, feature = "test-doubles")))]
use crate::process::boot::memory::MemoryProcessClient;
#[cfg(all(feature = "process-streaming", any(test, feature = "test-doubles")))]
use crate::process::MemoryProcessSession;
#[cfg(feature = "git")]
use crate::process::TeardownPolicy;
#[cfg(feature = "process")]
use crate::process::{self, ProcessSpyRecorder};
#[cfg(feature = "process-streaming")]
use crate::process::{ProcessSessionConfig, SessionSpyRecorder};

#[cfg(all(feature = "disk", any(test, feature = "test-doubles")))]
use crate::disk::MemoryDiskClient;
#[cfg(feature = "disk")]
use crate::disk::{DiskConfig, DiskSpyRecorder};

#[cfg(all(feature = "fs", any(test, feature = "test-doubles")))]
use crate::fs::MemoryFsClient;
#[cfg(feature = "fs")]
use crate::fs::{FsConfig, FsSpyRecorder};

#[cfg(all(feature = "node", any(test, feature = "test-doubles")))]
use crate::node::MemoryNodeClient;
#[cfg(feature = "node")]
use crate::node::{NodeConfig, NodeSpyRecorder};

#[cfg(all(feature = "process", not(any(test, feature = "test-doubles"))))]
type ProcessMemoryPlaceholder = std::convert::Infallible;
#[cfg(all(
    feature = "process-streaming",
    not(any(test, feature = "test-doubles"))
))]
type ProcessSessionMemoryPlaceholder = std::convert::Infallible;
#[cfg(all(feature = "disk", not(any(test, feature = "test-doubles"))))]
type DiskMemoryPlaceholder = std::convert::Infallible;
#[cfg(all(feature = "fs", not(any(test, feature = "test-doubles"))))]
type FsMemoryPlaceholder = std::convert::Infallible;
#[cfg(all(feature = "node", not(any(test, feature = "test-doubles"))))]
type NodeMemoryPlaceholder = std::convert::Infallible;

/// Underlying core wrapped by [`CoreMode::Spy`] (`Production` configuration or `Memory` double).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpyInner<ProdCfg, Mem> {
    Production(ProdCfg),
    #[cfg(any(test, feature = "test-doubles"))]
    Memory(Mem),
    #[cfg(not(any(test, feature = "test-doubles")))]
    #[doc(hidden)]
    _MemoryDisabled(std::convert::Infallible, std::marker::PhantomData<Mem>),
}

/// Boot-time core selection per client capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreMode<ProdCfg, Mem, Rec> {
    Production(ProdCfg),
    #[cfg(any(test, feature = "test-doubles"))]
    Memory(Mem),
    Spy {
        inner: SpyInner<ProdCfg, Mem>,
        recorder: Rec,
    },
    #[cfg(not(any(test, feature = "test-doubles")))]
    #[doc(hidden)]
    _MemoryDisabled(std::convert::Infallible, std::marker::PhantomData<Mem>),
}

impl<ProdCfg, Mem, Rec> CoreMode<ProdCfg, Mem, Rec> {
    pub fn production(config: ProdCfg) -> Self {
        Self::Production(config)
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn memory(double: Mem) -> Self {
        Self::Memory(double)
    }

    pub fn spy_production(config: ProdCfg, recorder: Rec) -> Self {
        Self::Spy {
            inner: SpyInner::Production(config),
            recorder,
        }
    }

    #[cfg(any(test, feature = "test-doubles"))]
    pub fn spy_memory(double: Mem, recorder: Rec) -> Self {
        Self::Spy {
            inner: SpyInner::Memory(double),
            recorder,
        }
    }
}

/// Core selection for the `process` client.
#[cfg(all(feature = "process", any(test, feature = "test-doubles")))]
pub type ProcessCoreMode = CoreMode<process::Config, MemoryProcessClient, ProcessSpyRecorder>;

/// Core selection for the `process` client.
#[cfg(all(feature = "process", not(any(test, feature = "test-doubles"))))]
pub type ProcessCoreMode = CoreMode<process::Config, ProcessMemoryPlaceholder, ProcessSpyRecorder>;

/// Core selection for the `process-streaming` session client.
#[cfg(all(feature = "process-streaming", any(test, feature = "test-doubles")))]
pub type ProcessSessionCoreMode =
    CoreMode<ProcessSessionConfig, MemoryProcessSession, SessionSpyRecorder>;

/// Core selection for the `process-streaming` session client.
#[cfg(all(
    feature = "process-streaming",
    not(any(test, feature = "test-doubles"))
))]
pub type ProcessSessionCoreMode =
    CoreMode<ProcessSessionConfig, ProcessSessionMemoryPlaceholder, SessionSpyRecorder>;

/// Core selection for the `disk` client.
#[cfg(all(feature = "disk", any(test, feature = "test-doubles")))]
pub type DiskCoreMode = CoreMode<DiskConfig, MemoryDiskClient, DiskSpyRecorder>;

#[cfg(all(feature = "disk", not(any(test, feature = "test-doubles"))))]
pub type DiskCoreMode = CoreMode<DiskConfig, DiskMemoryPlaceholder, DiskSpyRecorder>;

/// Core selection for the `fs` client.
#[cfg(all(feature = "fs", any(test, feature = "test-doubles")))]
pub type FsCoreMode = CoreMode<FsConfig, MemoryFsClient, FsSpyRecorder>;

#[cfg(all(feature = "fs", not(any(test, feature = "test-doubles"))))]
pub type FsCoreMode = CoreMode<FsConfig, FsMemoryPlaceholder, FsSpyRecorder>;

/// Core selection for the `node` client.
#[cfg(all(feature = "node", any(test, feature = "test-doubles")))]
pub type NodeCoreMode = CoreMode<NodeConfig, MemoryNodeClient, NodeSpyRecorder>;

#[cfg(all(feature = "node", not(any(test, feature = "test-doubles"))))]
pub type NodeCoreMode = CoreMode<NodeConfig, NodeMemoryPlaceholder, NodeSpyRecorder>;

forge_macros::render_template!(
    "kernel/forge-clients/resources/boot_facade.yaml",
    "kernel/forge-clients/templates/boot_config.tmpl",
    "kernel/forge-clients/resources/boot_facade.schema.yaml",
);

#[cfg(feature = "process")]
fn extract_process_config(mode: &ProcessCoreMode) -> &process::Config {
    match mode {
        CoreMode::Production(cfg)
        | CoreMode::Spy {
            inner: SpyInner::Production(cfg),
            ..
        } => cfg,
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem)
        | CoreMode::Spy {
            inner: SpyInner::Memory(mem),
            ..
        } => mem.config(),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

#[cfg(feature = "process")]
fn validate_process_mode(client_name: &str, mode: &ProcessCoreMode) -> Result<(), FacadeError> {
    extract_process_config(mode)
        .validate()
        .map_err(|err| FacadeError::Configuration(format!("{client_name} config invalid: {err}")))
}

#[cfg(feature = "process-streaming")]
fn validate_process_session_mode(mode: &ProcessSessionCoreMode) -> Result<(), FacadeError> {
    match mode {
        CoreMode::Production(_)
        | CoreMode::Spy {
            inner: SpyInner::Production(_),
            ..
        } => Ok(()),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(_)
        | CoreMode::Spy {
            inner: SpyInner::Memory(_),
            ..
        } => Ok(()),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

#[cfg(feature = "git")]
fn validate_git_config(git: &GitConfig) -> Result<(), FacadeError> {
    validate_process_mode("git.process", &git.core)?;
    let proc_cfg = extract_process_config(&git.core);
    let policy = &git.policy;

    if policy.program.trim().is_empty() {
        return Err(FacadeError::Configuration(
            "git.policy.program must not be empty or whitespace".into(),
        ));
    }
    if policy.timeout.is_zero() {
        return Err(FacadeError::Configuration(
            "git.policy.timeout must be greater than zero".into(),
        ));
    }
    if let Some(max_timeout) = proc_cfg.max_timeout {
        if policy.timeout > max_timeout {
            return Err(FacadeError::Configuration(format!(
                "git.policy.timeout ({:?}) exceeds process max_timeout ({max_timeout:?})",
                policy.timeout
            )));
        }
    }
    if policy.max_stdout == Some(0) {
        return Err(FacadeError::Configuration(
            "git.policy.max_stdout must not be Some(0)".into(),
        ));
    }
    if policy.max_stderr == Some(0) {
        return Err(FacadeError::Configuration(
            "git.policy.max_stderr must not be Some(0)".into(),
        ));
    }
    if let Some(cap) = proc_cfg.max_capture_bytes {
        if policy.max_stdout.is_some_and(|n| n > cap) {
            return Err(FacadeError::Configuration(format!(
                "git.policy.max_stdout exceeds process max_capture_bytes ({cap})"
            )));
        }
        if policy.max_stderr.is_some_and(|n| n > cap) {
            return Err(FacadeError::Configuration(format!(
                "git.policy.max_stderr exceeds process max_capture_bytes ({cap})"
            )));
        }
    }
    if let TeardownPolicy::ProcessGroup { grace, kill_wait } = policy.teardown {
        if grace.is_zero() && kill_wait.is_zero() {
            return Err(FacadeError::Configuration(
                "git.policy.teardown ProcessGroup requires non-zero grace or kill_wait".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(feature = "disk")]
fn validate_disk_mode(mode: &DiskCoreMode) -> Result<(), FacadeError> {
    match mode {
        CoreMode::Production(cfg)
        | CoreMode::Spy {
            inner: SpyInner::Production(cfg),
            ..
        } => cfg
            .validate()
            .map_err(|err| FacadeError::Configuration(format!("disk config invalid: {err}"))),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(_)
        | CoreMode::Spy {
            inner: SpyInner::Memory(_),
            ..
        } => Ok(()),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

#[cfg(feature = "fs")]
fn validate_fs_mode(mode: &FsCoreMode) -> Result<(), FacadeError> {
    match mode {
        CoreMode::Production(cfg)
        | CoreMode::Spy {
            inner: SpyInner::Production(cfg),
            ..
        } => cfg
            .validate()
            .map_err(|err| FacadeError::Configuration(format!("fs config invalid: {err}"))),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem)
        | CoreMode::Spy {
            inner: SpyInner::Memory(mem),
            ..
        } => mem
            .config()
            .validate()
            .map_err(|err| FacadeError::Configuration(format!("fs config invalid: {err}"))),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

#[cfg(feature = "node")]
fn validate_node_mode(mode: &NodeCoreMode) -> Result<(), FacadeError> {
    match mode {
        CoreMode::Production(cfg)
        | CoreMode::Spy {
            inner: SpyInner::Production(cfg),
            ..
        } => cfg
            .validate()
            .map_err(|err| FacadeError::Configuration(format!("node config invalid: {err}"))),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(_)
        | CoreMode::Spy {
            inner: SpyInner::Memory(_),
            ..
        } => Ok(()),
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _)
        | CoreMode::Spy {
            inner: SpyInner::_MemoryDisabled(never, _),
            ..
        } => match *never {},
    }
}

/// Typed failure from facade configuration, registration, factory construction, or disabled access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FacadeError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
    DisabledClient {
        client: &'static str,
        binding: &'static str,
    },
}

impl fmt::Display for FacadeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "forge-clients configuration error: {msg}"),
            Self::Registration(err) => write!(f, "forge-clients registration error: {err}"),
            Self::Construction(msg) => write!(f, "forge-clients construction error: {msg}"),
            Self::DisabledClient { client, binding } => write!(
                f,
                "forge-clients client {client:?} is disabled in FacadeConfig (missing binding {binding:?})"
            ),
        }
    }
}

impl Error for FacadeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Registration(err) => Some(err),
            Self::Configuration(_) | Self::Construction(_) | Self::DisabledClient { .. } => None,
        }
    }
}
