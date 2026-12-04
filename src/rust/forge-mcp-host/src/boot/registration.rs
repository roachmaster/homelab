//! MCP host client and server registration.

use crate::{Backend, FakePort, LivePort, McpServer, ReadClient};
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
        Backend::Live(Arc::unwrap_or_clone(self.port))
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
    reads: Option<Arc<dyn ReadClient>>,
    pg_dsn: Option<String>,
    dispatch_url: String,
    token: Option<String>,
}

impl Factory<LiveIoClient> for LiveClientFactory {
    type Error = BootError;

    fn create(&self) -> Result<LiveIoClient, Self::Error> {
        if self.reads.is_none() && self.pg_dsn.is_none() && self.token.is_none() {
            return Err(BootError::Construction(
                "live MCP client requires pg_dsn or dispatch token".into(),
            ));
        }
        let port = match &self.reads {
            Some(reads) => {
                LivePort::with_reads(reads.clone(), self.dispatch_url.clone(), self.token.clone())
            }
            None => LivePort::new(
                self.pg_dsn.clone(),
                self.dispatch_url.clone(),
                self.token.clone(),
            ),
        };
        Ok(LiveIoClient::new(port))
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
    register_live(config, None)
}

fn register_live(
    config: Config,
    reads: Option<Arc<dyn ReadClient>>,
) -> Result<PreparedGroup<Factories>, BootError> {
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
                reads,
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
    assemble_live(config, None)
}

/// Assembles the live server with a host-supplied read client.
pub fn assemble_with_reads(
    config: Config,
    reads: Arc<dyn ReadClient>,
) -> Result<Singleton<McpServer>, BootError> {
    assemble_live(config, Some(reads))
}

fn assemble_live(
    mut config: Config,
    reads: Option<Arc<dyn ReadClient>>,
) -> Result<Singleton<McpServer>, BootError> {
    config.require_mission_control = false;
    let frozen = Registry::new()
        .register(register_live(config, reads)?)
        .map_err(|rejected| BootError::Registration(rejected.reason().clone()))?
        .freeze()
        .map_err(|rejected| BootError::Construction(rejected.reason().to_string()))?;
    let ((), factories) = frozen.into_factories();
    let backend = factories.live_client.create()?.into_backend();
    let server = factories.server.bind(backend).create()?;
    Ok(Singleton::new(server))
}

#[cfg(any(test, feature = "test-doubles"))]
#[path = "memory.rs"]
pub mod memory;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
