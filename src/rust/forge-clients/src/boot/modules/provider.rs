//! Runtime facade bundle ([`Clients`]), [`FacadeFactory`], [`FacadeProvider`],
//! and effect-free `register(config)` staged before `Registry::freeze()`.

#[cfg(any(feature = "process", feature = "disk", feature = "node"))]
use super::config::{CoreMode, SpyInner};
use super::config::{FacadeConfig, FacadeError};
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;

#[cfg(feature = "git")]
use crate::process::SharedProcessIo;
#[cfg(feature = "process")]
use crate::process::{
    spy_process, DynProcessIo, ProcessCall, ProcessOps, ProcessService, SystemProcessClient,
    PROCESS_BINDING,
};

#[cfg(feature = "git")]
use crate::git::{GitClient, GitOps, GitRepo, GIT_BINDING};
#[cfg(feature = "git")]
use std::path::Path;

#[cfg(feature = "disk")]
use crate::disk::{spy_disk, DiskClientFactory, DiskOps, DiskService, DISK_BINDING};

#[cfg(feature = "node")]
use crate::node::{spy_node, NodeClientFactory, NodeOps, NodeService, NODE_BINDING};

/// Registry group identity for `forge_clients::boot`.
pub const GROUP_ID: &str = "forge.clients";

/// Root binding always published when `forge_clients::boot::register` succeeds.
pub const FACADE_BINDING: &str = "forge.clients.facade";

/// Boot-assembled collection of enabled `forge-clients` trait facades.
#[derive(Default)]
pub struct Clients {
    #[cfg(feature = "process")]
    process: Option<Arc<dyn ProcessOps>>,
    #[cfg(feature = "git")]
    git: Option<Arc<dyn GitOps>>,
    #[cfg(feature = "disk")]
    disk: Option<Arc<dyn DiskOps>>,
    #[cfg(feature = "node")]
    node: Option<Arc<dyn NodeOps>>,
}

impl fmt::Debug for Clients {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("Clients");
        #[cfg(feature = "process")]
        s.field("process", &self.process.is_some());
        #[cfg(feature = "git")]
        s.field("git", &self.git.is_some());
        #[cfg(feature = "disk")]
        s.field("disk", &self.disk.is_some());
        #[cfg(feature = "node")]
        s.field("node", &self.node.is_some());
        s.finish()
    }
}

impl Clients {
    /// Borrow the enabled `process` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "process")]
    pub fn process(&self) -> Result<&dyn ProcessOps, FacadeError> {
        self.process.as_deref().ok_or(FacadeError::DisabledClient {
            client: "process",
            binding: PROCESS_BINDING,
        })
    }

    /// Borrow the enabled `git` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "git")]
    pub fn git(&self) -> Result<&dyn GitOps, FacadeError> {
        self.git.as_deref().ok_or(FacadeError::DisabledClient {
            client: "git",
            binding: GIT_BINDING,
        })
    }

    /// Borrow the enabled `disk` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "disk")]
    pub fn disk(&self) -> Result<&dyn DiskOps, FacadeError> {
        self.disk.as_deref().ok_or(FacadeError::DisabledClient {
            client: "disk",
            binding: DISK_BINDING,
        })
    }

    /// Borrow the enabled `node` facade, or return [`FacadeError::DisabledClient`].
    #[cfg(feature = "node")]
    pub fn node(&self) -> Result<&dyn NodeOps, FacadeError> {
        self.node.as_deref().ok_or(FacadeError::DisabledClient {
            client: "node",
            binding: NODE_BINDING,
        })
    }
}

/// Repeatable `Factory` staged by [`register`] that constructs the configured
/// [`FacadeProvider`] after `Registry::freeze()`.
#[derive(Clone, Debug)]
pub struct FacadeFactory {
    config: FacadeConfig,
}

impl FacadeFactory {
    pub(crate) fn new(config: FacadeConfig) -> Self {
        Self { config }
    }

    /// Inspect the validated startup configuration held by this factory.
    pub fn config(&self) -> &FacadeConfig {
        &self.config
    }
}

impl Factory<FacadeProvider> for FacadeFactory {
    type Error = FacadeError;

    fn create(&self) -> Result<FacadeProvider, Self::Error> {
        self.config.validate()?;

        #[cfg_attr(
            not(any(
                feature = "process",
                feature = "git",
                feature = "disk",
                feature = "node"
            )),
            allow(unused_mut)
        )]
        let mut clients = Clients::default();

        #[cfg(feature = "process")]
        if let Some(mode) = &self.config.process {
            let io = build_process_io(mode);
            clients.process = Some(Arc::new(ProcessService::new(io)));
        }

        #[cfg(feature = "git")]
        if let Some(git_cfg) = &self.config.git {
            let io = build_process_io(&git_cfg.core);
            let git = GitClient::new(SharedProcessIo::new(io), git_cfg.policy.clone());
            clients.git = Some(Arc::new(git));
        }

        #[cfg(feature = "disk")]
        if let Some(mode) = &self.config.disk {
            let io = build_disk_io(mode)?;
            clients.disk = Some(Arc::new(DiskService::new(io)));
        }

        #[cfg(feature = "node")]
        if let Some(mode) = &self.config.node {
            let io = build_node_io(mode)?;
            clients.node = Some(Arc::new(NodeService::new(io)));
        }

        Ok(FacadeProvider::new(Arc::new(clients)))
    }
}

/// Shareable singleton provider injected into services that declare client binding requirements.
///
/// Wraps `Singleton<Arc<Clients>>` and implements `InstanceProvider<Arc<Clients>>` plus
/// direct accessors (`process()`, `process_call()`, `git()`, `git_repo()`, `disk()`, `node()`).
pub struct FacadeProvider {
    inner: Singleton<Arc<Clients>>,
}

impl fmt::Debug for FacadeProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FacadeProvider")
            .field("clients", self.clients())
            .finish()
    }
}

impl Clone for FacadeProvider {
    fn clone(&self) -> Self {
        match self.inner.acquire() {
            Ok(clients) => Self::new(Arc::clone(clients)),
            Err(never) => match never {},
        }
    }
}

impl FacadeProvider {
    /// Wrap an assembled `Arc<Clients>` into a [`FacadeProvider`].
    pub fn new(clients: Arc<Clients>) -> Self {
        Self {
            inner: Singleton::new(clients),
        }
    }

    /// Borrow the underlying [`Clients`] bundle.
    pub fn clients(&self) -> &Clients {
        match self.inner.acquire() {
            Ok(clients) => clients,
            Err(never) => match never {},
        }
    }

    /// Acquire the enabled `process` facade.
    #[cfg(feature = "process")]
    pub fn process(&self) -> Result<&dyn ProcessOps, FacadeError> {
        self.clients().process()
    }

    /// Begin building a fluent bounded subprocess call against the enabled `process` facade.
    #[cfg(feature = "process")]
    pub fn process_call(&self, program: impl Into<String>) -> Result<ProcessCall<'_>, FacadeError> {
        Ok(self.process()?.call(program))
    }

    /// Acquire the enabled `git` facade.
    #[cfg(feature = "git")]
    pub fn git(&self) -> Result<&dyn GitOps, FacadeError> {
        self.clients().git()
    }

    /// Bind `repo` into a fluent [`GitRepo`] handle against the enabled `git` facade.
    #[cfg(feature = "git")]
    pub fn git_repo<'a>(&'a self, repo: &'a Path) -> Result<GitRepo<'a>, FacadeError> {
        Ok(self.git()?.repo(repo))
    }

    /// Acquire the enabled `disk` facade.
    #[cfg(feature = "disk")]
    pub fn disk(&self) -> Result<&dyn DiskOps, FacadeError> {
        self.clients().disk()
    }

    /// Acquire the enabled `node` facade.
    #[cfg(feature = "node")]
    pub fn node(&self) -> Result<&dyn NodeOps, FacadeError> {
        self.clients().node()
    }
}

impl InstanceProvider<Arc<Clients>> for FacadeProvider {
    type Error = Infallible;
    type Lease<'a>
        = &'a Arc<Clients>
    where
        Self: 'a,
        Arc<Clients>: 'a;

    fn acquire<'a>(&'a self) -> Result<Self::Lease<'a>, Self::Error>
    where
        Arc<Clients>: 'a,
    {
        self.inner.acquire()
    }
}

/// Effect-free registrar validating `config` and dynamically publishing
/// [`FACADE_BINDING`] plus ONLY the bindings enabled in `config`.
///
/// If a client is `None` in `config`, its binding is omitted from `provides` so
/// any service declaring it in `requires` fails deterministically at
/// `Registry::freeze()` with `ValidationError::MissingRequirement`.
pub fn register(config: FacadeConfig) -> Result<PreparedGroup<FacadeFactory>, FacadeError> {
    config.validate()?;

    #[cfg_attr(
        not(any(
            feature = "process",
            feature = "git",
            feature = "disk",
            feature = "node"
        )),
        allow(unused_mut)
    )]
    let mut provides = vec![FACADE_BINDING];
    #[cfg(feature = "process")]
    if config.process.is_some() {
        provides.push(PROCESS_BINDING);
    }
    #[cfg(feature = "git")]
    if config.git.is_some() {
        provides.push(GIT_BINDING);
    }
    #[cfg(feature = "disk")]
    if config.disk.is_some() {
        provides.push(DISK_BINDING);
    }
    #[cfg(feature = "node")]
    if config.node.is_some() {
        provides.push(NODE_BINDING);
    }

    PreparedGroup::new(GROUP_ID, &provides, &[], FacadeFactory::new(config))
        .map_err(FacadeError::Registration)
}

#[cfg(feature = "process")]
fn build_process_io(mode: &super::config::ProcessCoreMode) -> Arc<DynProcessIo> {
    match mode {
        CoreMode::Production(cfg) => Arc::new(SystemProcessClient::new(cfg.clone())),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Arc::new(mem.clone()),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => Arc::new(spy_process(
                SystemProcessClient::new(cfg.clone()),
                recorder.clone(),
            )),
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Arc::new(spy_process(mem.clone(), recorder.clone())),
            #[cfg(not(any(test, feature = "test-doubles")))]
            SpyInner::_MemoryDisabled(never, _) => match *never {},
        },
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _) => match *never {},
    }
}

#[cfg(feature = "disk")]
fn build_disk_io(
    mode: &super::config::DiskCoreMode,
) -> Result<Arc<crate::disk::DynDiskIo>, FacadeError> {
    match mode {
        CoreMode::Production(cfg) => {
            let client = DiskClientFactory::from_config(cfg.clone())
                .map_err(|err| FacadeError::Configuration(err.to_string()))?
                .create()
                .map_err(|err| FacadeError::Construction(format!("disk init failed: {err}")))?;
            Ok(Arc::new(client))
        }
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Ok(Arc::new(mem.clone())),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => {
                let client = DiskClientFactory::from_config(cfg.clone())
                    .map_err(|err| FacadeError::Configuration(err.to_string()))?
                    .create()
                    .map_err(|err| FacadeError::Construction(format!("disk init failed: {err}")))?;
                Ok(Arc::new(spy_disk(client, recorder.clone())))
            }
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Ok(Arc::new(spy_disk(mem.clone(), recorder.clone()))),
            #[cfg(not(any(test, feature = "test-doubles")))]
            SpyInner::_MemoryDisabled(never, _) => match *never {},
        },
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _) => match *never {},
    }
}

#[cfg(feature = "node")]
fn build_node_io(
    mode: &super::config::NodeCoreMode,
) -> Result<Arc<crate::node::DynNodeIo>, FacadeError> {
    match mode {
        CoreMode::Production(cfg) => {
            let client = NodeClientFactory::from_config(cfg.clone())
                .map_err(|err| FacadeError::Configuration(err.to_string()))?
                .create()
                .map_err(|err| FacadeError::Construction(format!("node init failed: {err}")))?;
            Ok(Arc::new(client))
        }
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Ok(Arc::new(mem.clone())),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => {
                let client = NodeClientFactory::from_config(cfg.clone())
                    .map_err(|err| FacadeError::Configuration(err.to_string()))?
                    .create()
                    .map_err(|err| FacadeError::Construction(format!("node init failed: {err}")))?;
                Ok(Arc::new(spy_node(client, recorder.clone())))
            }
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Ok(Arc::new(spy_node(mem.clone(), recorder.clone()))),
            #[cfg(not(any(test, feature = "test-doubles")))]
            SpyInner::_MemoryDisabled(never, _) => match *never {},
        },
        #[cfg(not(any(test, feature = "test-doubles")))]
        CoreMode::_MemoryDisabled(never, _) => match *never {},
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facade_config_validate_rejects_invalid_enabled_configs_purely() {
        assert!(FacadeConfig::empty().validate().is_ok());

        #[cfg(feature = "process")]
        {
            let bad_process =
                FacadeConfig::empty().with_process(CoreMode::production(crate::process::Config {
                    allow_unbounded: false,
                    max_capture_bytes: Some(0),
                    max_timeout: None,
                }));
            assert!(matches!(
                bad_process.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }

        #[cfg(feature = "git")]
        {
            let bad_git =
                FacadeConfig::empty().with_git(super::super::config::GitConfig::production(
                    crate::process::Config {
                        allow_unbounded: false,
                        max_capture_bytes: None,
                        max_timeout: Some(std::time::Duration::from_secs(5)),
                    },
                    crate::git::GitPolicy::default()
                        .with_timeout(std::time::Duration::from_secs(30)),
                ));
            assert!(matches!(
                bad_git.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }

        #[cfg(feature = "disk")]
        {
            let bad_disk = FacadeConfig::empty().with_disk(CoreMode::production(
                crate::disk::DiskConfig::Native {
                    initial_directory: std::path::PathBuf::from("relative/path"),
                },
            ));
            assert!(matches!(
                bad_disk.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }

        #[cfg(feature = "node")]
        {
            let bad_node = FacadeConfig::empty().with_node(CoreMode::production(
                crate::node::NodeConfig::Local {
                    id: "bad/id".into(),
                },
            ));
            assert!(matches!(
                bad_node.validate(),
                Err(FacadeError::Configuration(_))
            ));
        }
    }
}
