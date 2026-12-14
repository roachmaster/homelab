//! CI service store, queue, and service registration.

use crate::service::config::{ConfigError, ServiceConfig, ServiceMode};
use crate::service::http::{bind_loopback, serve};
use crate::service::ledger::LedgerError;
use crate::service::supervisor::SupervisorEngine;
use crate::verifier::Stage1EvidenceRecorder;
use forge_clients::boot::{
    FacadeProvider, FACADE_BINDING, FS_BINDING, PROCESS_BINDING, PROCESS_STREAMING_BINDING,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

pub const GROUP_ID: &str = "forge.ci.service";
pub const SERVICE_BINDING: &str = "forge.ci.service.runtime";

/// Startup or construction failure for `forge-ci-service`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(ConfigError),
    Registration(RegistrationError),
    Ledger(LedgerError),
    Bind(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(e) => write!(f, "configuration error: {e}"),
            Self::Registration(e) => write!(f, "registration error: {e}"),
            Self::Ledger(e) => write!(f, "ledger initialization failed: {e}"),
            Self::Bind(m) => write!(f, "loopback bind failed: {m}"),
        }
    }
}

impl Error for BootError {}

/// Unbound recipe produced by [`register`] during effect-free bootstrap staging.
#[derive(Clone, Debug)]
pub struct CiServiceRecipe {
    config: ServiceConfig,
}

impl CiServiceRecipe {
    /// Bind the frozen [`FacadeProvider`] after `Registry::freeze()`.
    pub fn bind(self, facade: FacadeProvider) -> CiServiceFactory {
        CiServiceFactory {
            config: self.config,
            facade,
            stage1_evidence: None,
        }
    }
}

/// Factory constructed after `Registry::freeze()` that launches the verifier service.
#[derive(Clone)]
pub struct CiServiceFactory {
    config: ServiceConfig,
    facade: FacadeProvider,
    stage1_evidence: Option<Stage1EvidenceRecorder>,
}

impl CiServiceFactory {
    pub fn with_stage1_evidence(mut self, recorder: Stage1EvidenceRecorder) -> Self {
        self.stage1_evidence = Some(recorder);
        self
    }
}

impl std::fmt::Debug for CiServiceFactory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CiServiceFactory")
            .field("bind_addr", &self.config.bind_addr)
            .finish_non_exhaustive()
    }
}

impl Factory<RunningCiService> for CiServiceFactory {
    type Error = BootError;

    fn create(&self) -> Result<RunningCiService, Self::Error> {
        self.config.validate().map_err(BootError::Configuration)?;
        let (listener, bound_addr) =
            bind_loopback(self.config.bind_addr).map_err(BootError::Bind)?;
        let engine = SupervisorEngine::start_with_stage1_evidence(
            self.config.clone(),
            self.facade.clone(),
            self.stage1_evidence.clone(),
        )
        .map_err(BootError::Ledger)?;

        let stop = Arc::new(AtomicBool::new(false));
        let srv_stop = Arc::clone(&stop);
        let srv_engine = Arc::clone(&engine);
        let srv_token = Arc::new(self.config.bearer_token.clone());

        let http_thread = thread::Builder::new()
            .name("forge-ci-http-accept".into())
            .spawn(move || serve(listener, srv_engine, srv_token, srv_stop))
            .map_err(|e| BootError::Bind(format!("spawn http accept loop: {e}")))?;

        Ok(RunningCiService {
            bound_addr,
            engine,
            stop,
            http_thread: Some(http_thread),
            stage1_evidence: self.stage1_evidence.clone(),
        })
    }
}

/// Live handle to a running loopback `forge-ci-service` instance.
pub struct RunningCiService {
    bound_addr: SocketAddr,
    engine: Arc<SupervisorEngine>,
    stop: Arc<AtomicBool>,
    http_thread: Option<JoinHandle<()>>,
    stage1_evidence: Option<Stage1EvidenceRecorder>,
}

impl RunningCiService {
    pub fn stage1_evidence(&self) -> Option<&Stage1EvidenceRecorder> {
        self.stage1_evidence.as_ref()
    }

    pub fn bound_addr(&self) -> SocketAddr {
        self.bound_addr
    }

    pub fn engine(&self) -> &Arc<SupervisorEngine> {
        &self.engine
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.http_thread.take() {
            let _ = handle.join();
        }
        self.engine.stop();
    }
}

impl Drop for RunningCiService {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Effect-free registrar validating `config` and requiring [`FACADE_BINDING`],
/// [`FS_BINDING`], and [`PROCESS_STREAMING_BINDING`] before `Registry::freeze()`.
pub fn register(config: ServiceConfig) -> Result<PreparedGroup<CiServiceRecipe>, BootError> {
    config.validate().map_err(BootError::Configuration)?;
    let mut dependencies = match config.mode {
        ServiceMode::Verification => vec![FACADE_BINDING, FS_BINDING, PROCESS_STREAMING_BINDING],
        ServiceMode::Planning => vec![FACADE_BINDING],
    };
    if config.order2_command.is_some() {
        dependencies.push(PROCESS_BINDING);
    }
    PreparedGroup::new(
        GROUP_ID,
        &[SERVICE_BINDING],
        &dependencies,
        CiServiceRecipe { config },
    )
    .map_err(BootError::Registration)
}
