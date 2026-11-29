//! Standard `boot` module for `forge-mcp-host`.
//!
//! Wraps `LivePort` as an `IoClient` (`LiveIoClient`) behind `LiveClientFactory`,
//! stages `ServerRecipe` requiring `forge.mcp.mission_control`, provides
//! `assemble` using `Registry + Singleton`, and supports `register_with` and
//! `boot::memory` over `FakePort`.

use crate::{Backend, FakePort, LivePort, McpServer};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, Singleton};
use forge_mcp::boot::MISSION_CONTROL_BINDING;
use forge_mcp::{McError, McRequest, McResponse, MissionControlPort};
use std::error::Error;
use std::fmt;
use std::sync::Arc;

pub const GROUP_ID: &str = "forge.mcp_host";
pub const LIVE_CLIENT_BINDING: &str = "forge.mcp_host.live_client";
pub const SERVER_BINDING: &str = "forge.mcp_host.server";

/// Synchronous `IoClient` wrapper around `LivePort` (tokio-postgres + reqwest).
#[derive(Clone)]
pub struct LiveIoClient {
    port: Arc<LivePort>,
}

impl LiveIoClient {
    pub fn new(port: LivePort) -> Self {
        Self {
            port: Arc::new(port),
        }
    }

    pub fn into_backend(self) -> Backend {
        Backend::Live(LivePort::new(None, String::new(), None))
    }
}

impl IoClient for LiveIoClient {
    type Request = McRequest;
    type Response = McResponse;
    type Error = McError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| McError::Unavailable {
                detail: format!("tokio runtime unavailable: {err}"),
            })?;
        rt.block_on(self.port.execute(request))
    }
}

/// Pure startup configuration for `forge-mcp-host`.
#[derive(Clone)]
pub struct Config {
    pub pg_dsn: Option<String>,
    pub dispatch_url: String,
    pub token: Option<String>,
    pub require_mission_control: bool,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("pg_dsn", &self.pg_dsn.as_ref().map(|_| "<redacted>"))
            .field("dispatch_url", &self.dispatch_url)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("require_mission_control", &self.require_mission_control)
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pg_dsn: Some("postgresql://mcp@127.0.0.1:5432/homelab".into()),
            dispatch_url: "http://127.0.0.1:18080/v1/dispatch".into(),
            token: Some("configured-token".into()),
            require_mission_control: true,
        }
    }
}

impl Config {
    pub fn validate(&self) -> Result<(), BootError> {
        if !(self.dispatch_url.starts_with("http://") || self.dispatch_url.starts_with("https://"))
        {
            return Err(BootError::Configuration(
                "dispatch_url must start with http:// or https://".into(),
            ));
        }
        if let Some(dsn) = &self.pg_dsn {
            if dsn.trim().is_empty() {
                return Err(BootError::Configuration("pg_dsn must not be empty".into()));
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
            Self::Configuration(msg) => write!(f, "mcp-host configuration error: {msg}"),
            Self::Registration(err) => write!(f, "mcp-host registration error: {err}"),
            Self::Construction(msg) => write!(f, "mcp-host construction error: {msg}"),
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

/// Repeatable `Factory` for `LiveIoClient`.
#[derive(Clone)]
pub struct LiveClientFactory {
    pg_dsn: Option<String>,
    dispatch_url: String,
    token: Option<String>,
}

impl Factory<LiveIoClient> for LiveClientFactory {
    type Error = BootError;

    fn create(&self) -> Result<LiveIoClient, Self::Error> {
        if self.pg_dsn.is_none() && self.token.is_none() {
            return Err(BootError::Construction(
                "live MCP client requires pg_dsn or dispatch token".into(),
            ));
        }
        Ok(LiveIoClient::new(LivePort::new(
            self.pg_dsn.clone(),
            self.dispatch_url.clone(),
            self.token.clone(),
        )))
    }
}

/// 2-stage recipe for `McpServer`; binds a ready `Backend` after freeze.
#[derive(Clone, Copy, Debug, Default)]
pub struct ServerRecipe;

impl ServerRecipe {
    pub fn bind(self, backend: Backend) -> ServerFactory {
        ServerFactory {
            server: McpServer::new(backend),
        }
    }
}

/// Repeatable `Factory` returning a configured `McpServer`.
#[derive(Clone)]
pub struct ServerFactory {
    server: McpServer,
}

impl Factory<McpServer> for ServerFactory {
    type Error = BootError;

    fn create(&self) -> Result<McpServer, Self::Error> {
        Ok(self.server.clone())
    }
}

/// Generic repeatable `Factory` for caller-injected `IoClient` doubles.
#[derive(Clone, Debug)]
pub struct InjectedClientFactory<C> {
    client: C,
}

impl<C: Clone> Factory<C> for InjectedClientFactory<C> {
    type Error = BootError;

    fn create(&self) -> Result<C, Self::Error> {
        Ok(self.client.clone())
    }
}

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
#[derive(Clone)]
pub struct Factories {
    pub live_client: LiveClientFactory,
    pub server: ServerRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>`.
#[derive(Clone)]
pub struct GenericFactories<C> {
    pub client: InjectedClientFactory<C>,
    pub server: ServerFactory,
}

/// Effect-free production registrar for `forge-mcp-host`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let requires: &[&str] = if config.require_mission_control {
        &[MISSION_CONTROL_BINDING]
    } else {
        &[]
    };
    PreparedGroup::new(
        GROUP_ID,
        &[LIVE_CLIENT_BINDING, SERVER_BINDING],
        requires,
        Factories {
            live_client: LiveClientFactory {
                pg_dsn: config.pg_dsn,
                dispatch_url: config.dispatch_url,
                token: config.token,
            },
            server: ServerRecipe,
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting an injected `IoClient` and `FakePort`.
pub fn register_with<C>(
    config: Config,
    client: C,
    fake: FakePort,
) -> Result<PreparedGroup<GenericFactories<C>>, BootError>
where
    C: IoClient<Request = McRequest, Response = McResponse, Error = McError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[LIVE_CLIENT_BINDING, SERVER_BINDING],
        &[],
        GenericFactories {
            client: InjectedClientFactory { client },
            server: ServerFactory {
                server: McpServer::new(Backend::Fake(fake)),
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Assemble a host-scoped `Singleton<McpServer>` through `Registry::new()...freeze()?`.
pub fn assemble(config: Config) -> Result<Singleton<McpServer>, BootError> {
    let pg_dsn = config.pg_dsn.clone();
    let dispatch_url = config.dispatch_url.clone();
    let token = config.token.clone();
    let mut standalone = config;
    standalone.require_mission_control = false;
    let frozen = Registry::new()
        .register(register(standalone)?)
        .map_err(|rejected| BootError::Registration(rejected.reason().clone()))?
        .freeze()
        .map_err(|rejected| BootError::Construction(rejected.reason().to_string()))?;
    let ((), factories) = frozen.into_factories();
    let _client = factories.live_client.create()?;
    let server = factories
        .server
        .bind(Backend::Live(LivePort::new(pg_dsn, dispatch_url, token)))
        .create()?;
    Ok(Singleton::new(server))
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    pub use crate::FakePort as AsyncFakePort;
    pub use forge_mcp::boot::memory::{
        register as register_mission_control, FakePort as MemoryClient, MemorySeed,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{register_mission_control, MemoryClient, MemorySeed};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use forge_mcp::WorkView;

    // Conformance Test 1: register() performs zero I/O (bad config rejected purely, missing endpoints fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config {
            dispatch_url: "ftp://invalid".into(),
            ..Config::default()
        };
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let unconfigured = Config {
            pg_dsn: None,
            dispatch_url: "http://127.0.0.1:18080/v1/dispatch".into(),
            token: None,
            require_mission_control: false,
        };
        let group = register(unconfigured).expect("register succeeds without I/O");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(
            f.live_client.create(),
            Err(BootError::Construction(_))
        ));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register_mission_control(MemorySeed::default()).unwrap())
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
        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.mcp_host.conflict", &[SERVER_BINDING], &[], ()).unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: SERVER_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        assert_eq!(conflict.into_parts().0.freeze().unwrap().group_count(), 2);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let missing = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing mission_control binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, binding }
                if group == GROUP_ID && binding == MISSION_CONTROL_BINDING
        ));

        let misordered = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .register(register_mission_control(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered mission_control group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over FakePort
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let client = MemoryClient::new();
        client.seed_work(WorkView {
            task_id: "t-1".into(),
            status: "queued".into(),
            agent_profile: "codex".into(),
            base_revision: "rev1".into(),
        });
        let frozen = Registry::new()
            .register(register_with(Config::default(), client, FakePort).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();
        let client_prov = Singleton::new(f.client.create().unwrap());
        let resp = client_prov
            .acquire()
            .unwrap()
            .execute(McRequest::WorkGet {
                task_id: "t-1".into(),
            })
            .unwrap();
        assert!(matches!(resp, McResponse::Work(v) if v.status == "queued"));

        let srv_prov = Transient::new(f.server);
        let _srv = srv_prov.acquire().unwrap();
        let host = assemble(Config::default()).unwrap();
        let _ = host.acquire().unwrap();
    }
}
