//! Runtime facade bundle ([`Clients`]), [`FacadeFactory`], [`FacadeProvider`],
//! and effect-free `register(config)` staged before `Registry::freeze()`.

#[cfg(test)]
#[allow(unused_imports)]
use super::config::CoreMode as _;
#[cfg(any(
    feature = "process",
    feature = "process-streaming",
    feature = "disk",
    feature = "fs",
    feature = "node"
))]
use super::config::{CoreMode, SpyInner};
use super::config::{FacadeConfig, FacadeError};
use forge_core::bootstrap::PreparedGroup;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::convert::Infallible;
use std::fmt;
use std::sync::Arc;

#[cfg(feature = "disk")]
use crate::disk::{spy_disk, DiskClientFactory, DiskOps, DiskService, DISK_BINDING};
#[cfg(feature = "fs")]
use crate::fs::{spy_fs, DynFsIo, FsOps, FsService, SystemFsClient, FS_BINDING};
#[cfg(feature = "git")]
use crate::git::GitRepo;
#[cfg(feature = "node")]
use crate::node::{spy_node, NodeClientFactory, NodeOps, NodeService, NODE_BINDING};
#[cfg(feature = "process")]
use crate::process::{
    spy_process, DynProcessIo, ProcessCall, ProcessOps, ProcessService, SystemProcessClient,
    PROCESS_BINDING,
};
#[cfg(feature = "process-streaming")]
use crate::process::{
    ProcessSessionOps, ProcessSessionService, SpyProcessSession, SystemProcessSession,
    PROCESS_STREAMING_BINDING,
};
#[cfg(feature = "git")]
use std::path::Path;

/// Registry group identity for `forge_clients::boot`.
pub const GROUP_ID: &str = "forge.clients";

/// Root binding always published when `forge_clients::boot::register` succeeds.
pub const FACADE_BINDING: &str = "forge.clients.facade";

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

    pub fn config(&self) -> &FacadeConfig {
        &self.config
    }
}

/// Shareable singleton provider injected into services that declare client binding requirements.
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
    pub fn new(clients: Arc<Clients>) -> Self {
        Self {
            inner: Singleton::new(clients),
        }
    }

    pub fn clients(&self) -> &Clients {
        match self.inner.acquire() {
            Ok(clients) => clients,
            Err(never) => match never {},
        }
    }

    #[cfg(feature = "process")]
    pub fn process_call(&self, program: impl Into<String>) -> Result<ProcessCall<'_>, FacadeError> {
        Ok(self.process()?.call(program))
    }

    #[cfg(feature = "git")]
    pub fn git_repo<'a>(&'a self, repo: &'a Path) -> Result<GitRepo<'a>, FacadeError> {
        Ok(self.git()?.repo(repo))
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

forge_macros::render_template!(
    "forge-clients/resources/boot_facade.yaml",
    "forge-clients/templates/boot_provider.tmpl",
    "forge-clients/resources/boot_facade.schema.yaml",
);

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

#[cfg(feature = "process-streaming")]
fn build_process_session_ops(
    mode: &super::config::ProcessSessionCoreMode,
) -> Arc<dyn ProcessSessionOps> {
    match mode {
        CoreMode::Production(cfg) => Arc::new(SystemProcessSession::new(cfg.clone())),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Arc::new(mem.clone()),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => Arc::new(SpyProcessSession::new(
                Arc::new(SystemProcessSession::new(cfg.clone())),
                recorder.clone(),
            )),
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Arc::new(SpyProcessSession::new(
                Arc::new(mem.clone()),
                recorder.clone(),
            )),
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

#[cfg(feature = "fs")]
fn build_fs_io(mode: &super::config::FsCoreMode) -> Arc<DynFsIo> {
    match mode {
        CoreMode::Production(cfg) => Arc::new(SystemFsClient::new(cfg.clone())),
        #[cfg(any(test, feature = "test-doubles"))]
        CoreMode::Memory(mem) => Arc::new(mem.clone()),
        CoreMode::Spy { inner, recorder } => match inner {
            SpyInner::Production(cfg) => {
                Arc::new(spy_fs(SystemFsClient::new(cfg.clone()), recorder.clone()))
            }
            #[cfg(any(test, feature = "test-doubles"))]
            SpyInner::Memory(mem) => Arc::new(spy_fs(mem.clone(), recorder.clone())),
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
#[path = "provider_test.rs"]
mod tests;
