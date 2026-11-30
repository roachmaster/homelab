//! Standard `boot` module for `forge-ide-web-host`.
//!
//! Exports `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` contracts for relays/inspection/assets, effect-free
//! `register` / `register_with`, host `assemble`, and `boot::memory` doubles.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::config::HostConfig;
use crate::host::HostError;
use crate::service::{Host, HostFactory, InspectionPort};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, Singleton};
use forge_ide::remote::{InspectReply, RemoteInspectInput};
use forge_ide::remote_source::{RemoteSourceInput, SourceReply};
use forge_remote::RemoteError;
use forge_remote_https::managed_write::{ManagedCall, ManagedReply};
use std::error::Error;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub const GROUP_ID: &str = "forge.ide_web_host";
pub const ASSETS_BINDING: &str = "forge.ide_web_host.assets";
pub const RELAYS_BINDING: &str = "forge.ide_web_host.relays";
pub const SERVICE_BINDING: &str = "forge.ide_web_host.service";

/// Upstream HTTPS client binding declared when composed in a multi-group host.
pub const REMOTE_HTTPS_BINDING: &str = "forge.remote_https.client";

/// Upstream generated web assets binding declared when composed in a multi-group host.
pub const WEB_ASSETS_BINDING: &str = "forge.ide_web.assets";

/// Logical portal backend relay family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RelayKind {
    Chat,
    Studio,
    Usage,
    Work,
}

/// Prepared relay HTTP request over the `IoClient` seam.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayRequest {
    pub kind: RelayKind,
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

/// Typed relay HTTP response over the `IoClient` seam.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Prepared inspection/source/managed-write request wrapping `InspectionPort`.
pub enum InspectionRequest {
    Inspect(RemoteInspectInput),
    Source(RemoteSourceInput),
    ManagedWrite(ManagedCall),
}

/// Typed outcome from an `InspectionRequest`.
pub enum InspectionResponse {
    Inspect(InspectReply),
    Source(SourceReply),
    ManagedWrite(ManagedReply),
}

/// `IoClient` adapter over any `InspectionPort` implementation.
pub struct InspectionIoClient<P> {
    port: Arc<P>,
}

impl<P> Clone for InspectionIoClient<P> {
    fn clone(&self) -> Self {
        Self {
            port: Arc::clone(&self.port),
        }
    }
}

impl<P> InspectionIoClient<P> {
    pub fn new(port: Arc<P>) -> Self {
        Self { port }
    }
}

impl<P: InspectionPort> IoClient for InspectionIoClient<P> {
    type Request = InspectionRequest;
    type Response = InspectionResponse;
    type Error = RemoteError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            InspectionRequest::Inspect(input) => {
                self.port.inspect(input).map(InspectionResponse::Inspect)
            }
            InspectionRequest::Source(input) => {
                self.port.source(input).map(InspectionResponse::Source)
            }
            InspectionRequest::ManagedWrite(input) => self
                .port
                .managed_write(input)
                .map(InspectionResponse::ManagedWrite),
        }
    }
}

/// Prepared static asset read request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetReadRequest {
    pub path: String,
}

/// Typed static asset response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetReadResponse {
    pub bytes: Vec<u8>,
}

/// Pure startup configuration for `forge-ide-web-host`.
#[derive(Clone, Debug)]
pub struct Config {
    pub host: HostConfig,
    pub require_upstream: bool,
}

impl Config {
    pub fn new(host: HostConfig) -> Self {
        Self {
            host,
            require_upstream: true,
        }
    }

    pub fn standalone(host: HostConfig) -> Self {
        Self {
            host,
            require_upstream: false,
        }
    }

    /// Pure configuration validation without filesystem or network I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        self.host
            .validate()
            .map_err(|err| BootError::Configuration(err.to_string()))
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
            Self::Configuration(msg) => write!(f, "ide-web-host configuration error: {msg}"),
            Self::Registration(err) => write!(f, "ide-web-host registration error: {err}"),
            Self::Construction(msg) => write!(f, "ide-web-host construction error: {msg}"),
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

/// Repeatable `Factory` verifying the configured static asset root on `create()`.
#[derive(Clone, Debug)]
pub struct AssetsRootFactory {
    root: PathBuf,
}

impl Factory<PathBuf> for AssetsRootFactory {
    type Error = BootError;

    fn create(&self) -> Result<PathBuf, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.root).map_err(|err| {
            BootError::Construction(format!(
                "web assets root {} unavailable: {err}",
                self.root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "web assets root {} must be a real directory",
                self.root.display()
            )));
        }
        Ok(self.root.clone())
    }
}

/// Repeatable `Factory` wrapping `HostFactory` with `BootError`.
#[derive(Clone)]
pub struct ServiceHostFactory {
    inner: HostFactory,
}

impl ServiceHostFactory {
    pub fn inner(&self) -> &HostFactory {
        &self.inner
    }
}

impl Factory<Host> for ServiceHostFactory {
    type Error = BootError;

    fn create(&self) -> Result<Host, Self::Error> {
        self.inner
            .create()
            .map_err(|err| BootError::Construction(err.to_string()))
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
#[derive(Clone)]
pub struct Factories {
    pub assets: AssetsRootFactory,
    pub service: ServiceHostFactory,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>`.
#[derive(Clone)]
pub struct GenericFactories<A, R, I> {
    pub assets: InjectedFactory<A>,
    pub relays: InjectedFactory<R>,
    pub inspection: InjectedFactory<I>,
}

/// Effect-free production registrar for `forge-ide-web-host`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let requires: &[&str] = if config.require_upstream {
        &[REMOTE_HTTPS_BINDING, WEB_ASSETS_BINDING]
    } else {
        &[]
    };
    let root = config.host.assets.clone();
    PreparedGroup::new(
        GROUP_ID,
        &[ASSETS_BINDING, RELAYS_BINDING, SERVICE_BINDING],
        requires,
        Factories {
            assets: AssetsRootFactory { root },
            service: ServiceHostFactory {
                inner: HostFactory::new(config.host),
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected asset, relay, and inspection doubles.
pub fn register_with<A, R, I>(
    config: Config,
    assets: A,
    relays: R,
    inspection: I,
) -> Result<PreparedGroup<GenericFactories<A, R, I>>, BootError>
where
    A: IoClient<Request = AssetReadRequest, Response = AssetReadResponse, Error = BootError>
        + Clone,
    R: IoClient<Request = RelayRequest, Response = RelayResponse, Error = BootError> + Clone,
    I: IoClient<Request = InspectionRequest, Response = InspectionResponse, Error = RemoteError>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[ASSETS_BINDING, RELAYS_BINDING, SERVICE_BINDING],
        &[],
        GenericFactories {
            assets: InjectedFactory { value: assets },
            relays: InjectedFactory { value: relays },
            inspection: InjectedFactory { value: inspection },
        },
    )
    .map_err(BootError::Registration)
}

/// Assemble a standalone host through `Registry::new()...freeze()?` and wrap it
/// in a host-scoped `Singleton` provider after freeze.
pub fn assemble(config: HostConfig) -> Result<Singleton<Host>, BootError> {
    let frozen = Registry::new()
        .register(register(Config::standalone(config))?)
        .map_err(|rejected| BootError::Registration(rejected.reason().clone()))?
        .freeze()
        .map_err(|rejected| BootError::Construction(rejected.reason().to_string()))?;
    let ((), factories) = frozen.into_factories();
    let _assets_root = factories.assets.create()?;
    let host = factories.service.create()?;
    Ok(Singleton::new(host))
}

/// Backward-compatible wrapper preserving `register_host`.
pub fn register_host_legacy(
    id: impl Into<String>,
    config: HostConfig,
) -> Result<PreparedGroup<HostFactory>, HostError> {
    crate::register_host(id, config)
}

#[cfg(test)]
mod tests;
