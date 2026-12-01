//! Standard `boot` module for `forge-portal-release-actor`.
//!
//! Wraps `SystemPort` (`SystemRequest` / `SystemResponse`) and portal health
//! probing (`ProbeRequest` / `ProbeResponse`) behind `IoClient` ports and
//! `Factory` impls, declares `requires: [forge.jenkins.client]`, and exports
//! `boot::memory::FakeSystem` and `MemoryProbe`.

use crate::system::{FacadeSubprocessSystem, SubprocessSystem, SystemPort};
use forge_clients::boot::{FacadeProvider, FACADE_BINDING};
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_jenkins::boot::CLIENT_BINDING as JENKINS_CLIENT_BINDING;
use serde_json::{Map, Value};
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

pub const GROUP_ID: &str = "forge.portal_release_actor";
pub const SYSTEM_BINDING: &str = "forge.portal_release_actor.system";
pub const PROBE_BINDING: &str = "forge.portal_release_actor.probe";
pub const ACTOR_BINDING: &str = "forge.portal_release_actor.actor";

/// Prepared system operation wrapping `SystemPort`.
#[derive(Clone, Debug, PartialEq)]
pub enum SystemRequest {
    Show(String),
    Current,
    Reload,
    Restart,
    RestartPending,
    EnsureEntryBridge,
    CandidateStop(String),
}

/// Typed outcome from a `SystemRequest`.
#[derive(Clone, Debug, PartialEq)]
pub enum SystemResponse {
    Property(String),
    Current(Map<String, Value>),
    Flag(bool),
    Unit,
}

fn execute_system_request(
    sys: &dyn SystemPort,
    request: SystemRequest,
) -> Result<SystemResponse, String> {
    match request {
        SystemRequest::Show(key) => sys.show(&key).map(SystemResponse::Property),
        SystemRequest::Current => sys.current().map(SystemResponse::Current),
        SystemRequest::Reload => sys.reload().map(|()| SystemResponse::Unit),
        SystemRequest::Restart => sys.restart().map(|()| SystemResponse::Unit),
        SystemRequest::RestartPending => sys.restart_pending().map(SystemResponse::Flag),
        SystemRequest::EnsureEntryBridge => {
            sys.ensure_entry_bridge().map(|()| SystemResponse::Unit)
        }
        SystemRequest::CandidateStop(id) => sys.candidate_stop(&id).map(|()| SystemResponse::Unit),
    }
}

/// Production `IoClient` delegating to `SubprocessSystem`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemIoClient;

impl IoClient for SystemIoClient {
    type Request = SystemRequest;
    type Response = SystemResponse;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        execute_system_request(&SubprocessSystem, request)
    }
}

/// Facade-backed `SystemRequest` `IoClient` delegating to `FacadeSubprocessSystem`.
#[derive(Clone, Debug)]
pub struct FacadeSystemIoClient {
    system: FacadeSubprocessSystem,
}

impl FacadeSystemIoClient {
    pub fn new(facade: FacadeProvider) -> Self {
        Self {
            system: FacadeSubprocessSystem::new(facade),
        }
    }
}

impl IoClient for FacadeSystemIoClient {
    type Request = SystemRequest;
    type Response = SystemResponse;
    type Error = String;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        execute_system_request(&self.system, request)
    }
}

/// Prepared portal health probe request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeRequest {
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Typed portal health probe outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeResponse {
    pub healthy: bool,
    pub status: u16,
}

/// Production TCP probe `IoClient`.
#[derive(Clone, Debug)]
pub struct TcpProbeClient {
    timeout_secs: u64,
}

impl TcpProbeClient {
    pub fn new(timeout_secs: u64) -> Self {
        Self { timeout_secs }
    }
}

impl IoClient for TcpProbeClient {
    type Request = ProbeRequest;
    type Response = ProbeResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        use std::net::{TcpStream, ToSocketAddrs};
        use std::time::Duration;
        let addr = format!("{}:{}", request.host, request.port);
        let sock = addr
            .to_socket_addrs()
            .map_err(|err| BootError::Construction(err.to_string()))?
            .next()
            .ok_or_else(|| BootError::Construction("probe address unresolved".into()))?;
        TcpStream::connect_timeout(&sock, Duration::from_secs(self.timeout_secs))
            .map_err(|err| BootError::Construction(err.to_string()))?;
        Ok(ProbeResponse {
            healthy: true,
            status: 200,
        })
    }
}

/// Pure startup configuration for `forge-portal-release-actor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub release_root: PathBuf,
    pub probe_timeout_secs: u64,
    pub require_jenkins_client: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            release_root: PathBuf::from("/var/lib/forge/releases"),
            probe_timeout_secs: 5,
            require_jenkins_client: true,
        }
    }
}

impl Config {
    pub fn new(release_root: impl Into<PathBuf>) -> Self {
        Self {
            release_root: release_root.into(),
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<(), BootError> {
        if !self.release_root.is_absolute()
            || self.release_root.as_os_str().is_empty()
            || self
                .release_root
                .components()
                .any(|c| c == Component::ParentDir)
        {
            return Err(BootError::Configuration(
                "release_root must be an absolute path without parent segments".into(),
            ));
        }
        if !(1..=60).contains(&self.probe_timeout_secs) {
            return Err(BootError::Configuration(
                "probe_timeout_secs must be within 1..=60".into(),
            ));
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
            Self::Configuration(msg) => write!(f, "release-actor configuration error: {msg}"),
            Self::Registration(err) => write!(f, "release-actor registration error: {err}"),
            Self::Construction(msg) => write!(f, "release-actor construction error: {msg}"),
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

/// Repeatable `Factory` for `SystemIoClient` verifying `release_root` on `create()`.
#[derive(Clone, Debug)]
pub struct SystemFactory {
    release_root: PathBuf,
}

impl Factory<SystemIoClient> for SystemFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemIoClient, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.release_root).map_err(|err| {
            BootError::Construction(format!(
                "release_root {} unavailable: {err}",
                self.release_root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "release_root {} must be a real directory",
                self.release_root.display()
            )));
        }
        Ok(SystemIoClient)
    }
}

/// Repeatable `Factory` for `TcpProbeClient`.
#[derive(Clone, Debug)]
pub struct ProbeFactory {
    timeout_secs: u64,
}

impl Factory<TcpProbeClient> for ProbeFactory {
    type Error = BootError;

    fn create(&self) -> Result<TcpProbeClient, Self::Error> {
        Ok(TcpProbeClient::new(self.timeout_secs))
    }
}

/// Bound actor handle uniting system and probe `IoClient` ports.
#[derive(Clone, Debug)]
pub struct ActorHandle<S, P> {
    pub release_root: PathBuf,
    pub system: S,
    pub probe: P,
}

/// 2-stage recipe for `ActorHandle<S, P>`.
#[derive(Clone, Debug)]
pub struct ActorRecipe {
    release_root: PathBuf,
}

impl ActorRecipe {
    pub fn bind<S, P>(self, system: S, probe: P) -> ActorFactory<S, P>
    where
        S: IoClient<Request = SystemRequest, Response = SystemResponse, Error = String> + Clone,
        P: IoClient<Request = ProbeRequest, Response = ProbeResponse, Error = BootError> + Clone,
    {
        ActorFactory {
            release_root: self.release_root,
            system,
            probe,
        }
    }
}

/// Repeatable `Factory` producing `ActorHandle<S, P>`.
#[derive(Clone, Debug)]
pub struct ActorFactory<S, P> {
    release_root: PathBuf,
    system: S,
    probe: P,
}

impl<S, P> Factory<ActorHandle<S, P>> for ActorFactory<S, P>
where
    S: IoClient<Request = SystemRequest, Response = SystemResponse, Error = String> + Clone,
    P: IoClient<Request = ProbeRequest, Response = ProbeResponse, Error = BootError> + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<ActorHandle<S, P>, Self::Error> {
        Ok(ActorHandle {
            release_root: self.release_root.clone(),
            system: self.system.clone(),
            probe: self.probe.clone(),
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
    pub system: SystemFactory,
    pub probe: ProbeFactory,
    pub actor: ActorRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<S, P> {
    pub system: InjectedFactory<S>,
    pub probe: InjectedFactory<P>,
    pub actor: ActorFactory<S, P>,
}

/// Effect-free production registrar for `forge-portal-release-actor`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let requires: &[&str] = if config.require_jenkins_client {
        &[JENKINS_CLIENT_BINDING]
    } else {
        &[]
    };
    PreparedGroup::new(
        GROUP_ID,
        &[SYSTEM_BINDING, PROBE_BINDING, ACTOR_BINDING],
        requires,
        Factories {
            system: SystemFactory {
                release_root: config.release_root.clone(),
            },
            probe: ProbeFactory {
                timeout_secs: config.probe_timeout_secs,
            },
            actor: ActorRecipe {
                release_root: config.release_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected system and probe doubles.
pub fn register_with<S, P>(
    config: Config,
    system: S,
    probe: P,
) -> Result<PreparedGroup<GenericFactories<S, P>>, BootError>
where
    S: IoClient<Request = SystemRequest, Response = SystemResponse, Error = String> + Clone,
    P: IoClient<Request = ProbeRequest, Response = ProbeResponse, Error = BootError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[SYSTEM_BINDING, PROBE_BINDING, ACTOR_BINDING],
        &[],
        GenericFactories {
            system: InjectedFactory {
                value: system.clone(),
            },
            probe: InjectedFactory {
                value: probe.clone(),
            },
            actor: ActorFactory {
                release_root: config.release_root,
                system,
                probe,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Facade-bound factory bundle returned by [`register_with_facade`].
#[derive(Clone, Debug)]
pub struct FacadeFactories {
    pub release_root: PathBuf,
    pub probe: ProbeFactory,
    pub actor: ActorRecipe,
}

impl FacadeFactories {
    pub fn bind_system(&self, facade: FacadeProvider) -> Result<FacadeSystemIoClient, BootError> {
        SystemFactory {
            release_root: self.release_root.clone(),
        }
        .create()?;
        Ok(FacadeSystemIoClient::new(facade))
    }
}

/// Effect-free facade registrar requiring `forge.clients.facade` and `forge.clients.process`
/// (plus `forge.jenkins.client` when `config.require_jenkins_client` is true) at `Registry::freeze()`.
pub fn register_with_facade(config: Config) -> Result<PreparedGroup<FacadeFactories>, BootError> {
    config.validate()?;
    let requires: &[&str] = if config.require_jenkins_client {
        &[
            JENKINS_CLIENT_BINDING,
            FACADE_BINDING,
            CLIENT_PROCESS_BINDING,
        ]
    } else {
        &[FACADE_BINDING, CLIENT_PROCESS_BINDING]
    };
    PreparedGroup::new(
        GROUP_ID,
        &[SYSTEM_BINDING, PROBE_BINDING, ACTOR_BINDING],
        requires,
        FacadeFactories {
            release_root: config.release_root.clone(),
            probe: ProbeFactory {
                timeout_secs: config.probe_timeout_secs,
            },
            actor: ActorRecipe {
                release_root: config.release_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.portal_release_actor.memory";

    #[derive(Default, Debug)]
    struct SystemState {
        properties: BTreeMap<String, String>,
        reloaded: usize,
        restarted: usize,
        restart_pending: bool,
    }

    /// In-memory `SystemRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct FakeSystem {
        state: Arc<Mutex<SystemState>>,
    }

    impl FakeSystem {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn set_property(&self, key: impl Into<String>, value: impl Into<String>) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .properties
                .insert(key.into(), value.into());
        }

        pub fn reload_count(&self) -> usize {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .reloaded
        }
    }

    impl IoClient for FakeSystem {
        type Request = SystemRequest;
        type Response = SystemResponse;
        type Error = String;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                SystemRequest::Show(key) => Ok(SystemResponse::Property(
                    state.properties.get(&key).cloned().unwrap_or_default(),
                )),
                SystemRequest::Current => Ok(SystemResponse::Current(Map::new())),
                SystemRequest::Reload => {
                    state.reloaded += 1;
                    Ok(SystemResponse::Unit)
                }
                SystemRequest::Restart => {
                    state.restarted += 1;
                    Ok(SystemResponse::Unit)
                }
                SystemRequest::RestartPending => Ok(SystemResponse::Flag(state.restart_pending)),
                SystemRequest::EnsureEntryBridge | SystemRequest::CandidateStop(_) => {
                    Ok(SystemResponse::Unit)
                }
            }
        }
    }

    /// In-memory `ProbeRequest` `IoClient` double.
    #[derive(Clone, Copy, Debug)]
    pub struct MemoryProbe {
        pub healthy: bool,
        pub status: u16,
    }

    impl Default for MemoryProbe {
        fn default() -> Self {
            Self {
                healthy: true,
                status: 200,
            }
        }
    }

    impl IoClient for MemoryProbe {
        type Request = ProbeRequest;
        type Response = ProbeResponse;
        type Error = BootError;

        fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
            Ok(ProbeResponse {
                healthy: self.healthy,
                status: self.status,
            })
        }
    }

    /// Stage an in-memory upstream Jenkins client binding to satisfy `register(config)` in tests.
    pub fn register_upstream() -> Result<PreparedGroup<()>, BootError> {
        PreparedGroup::new(MEMORY_GROUP_ID, &[JENKINS_CLIENT_BINDING], &[], ())
            .map_err(BootError::Registration)
    }
}

#[cfg(test)]
#[path = "boot_test.rs"]
mod tests;
