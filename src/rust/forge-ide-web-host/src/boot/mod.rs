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
mod tests {
    use super::*;
    use crate::boot::memory::{
        MemoryAssetsClient, MemoryInspectionClient, MemoryRelayClient, MemorySeed,
    };
    use crate::{HostLimits, SessionAuth};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    fn sample_host_config(assets: PathBuf) -> HostConfig {
        use crate::NodeConfig;
        use forge_remote::Target;
        use forge_remote_https::{ClientConfig, Credentials, Limits};
        HostConfig {
            bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            public_origin: None,
            session_auth: SessionAuth::Pairing,
            assets,
            alternate_cooked_assets: None,
            cooked_replay_archive: None,
            chat: None,
            studio: None,
            work: None,
            usage: None,
            nodes: vec![NodeConfig {
                key: "lab".into(),
                label: "Lab".into(),
                projects: vec!["workspace".into()],
                transport: ClientConfig::MutualTls {
                    address: "127.0.0.1:1".parse().unwrap(),
                    server_name: "localhost".into(),
                    target: Target::new("node", "host").unwrap(),
                    roots: vec![vec![1]],
                    credentials: Credentials {
                        certificate_chain: vec![vec![1]],
                        private_key_pkcs8: vec![1],
                    },
                    limits: Limits::default(),
                },
            }],
            limits: HostLimits::default(),
        }
    }

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let mut bad = sample_host_config(PathBuf::from("/tmp"));
        bad.bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)), 8080);
        assert!(matches!(
            register(Config::standalone(bad)),
            Err(BootError::Configuration(_))
        ));

        let missing_dir = PathBuf::from("/nonexistent/forge-ide-web-host-assets");
        let group = register(Config::standalone(sample_host_config(missing_dir)))
            .expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), factories) = frozen.into_factories();
        assert!(matches!(
            factories.assets.create(),
            Err(BootError::Construction(_))
        ));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let cfg = Config::standalone(sample_host_config(PathBuf::from("/tmp")));
        let reg = Registry::new()
            .register(register(cfg.clone()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(cfg).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.ide_web_host.conflict", &[RELAYS_BINDING], &[], ())
                    .unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: RELAYS_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 1);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let cfg = Config::new(sample_host_config(PathBuf::from("/tmp")));
        let missing = Registry::new()
            .register(register(cfg.clone()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing upstream bindings fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
        ));

        let misordered = Registry::new()
            .register(register(cfg).unwrap())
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
        let assets = MemoryAssetsClient::new();
        assets.seed("/index.html", b"<!doctype html>");
        let relays = MemoryRelayClient::new();
        relays.seed(RelayKind::Work, "/v1/tasks", 200, b"{\"tasks\":[]}");
        let inspection = MemoryInspectionClient::forbidden();

        let cfg = Config::standalone(sample_host_config(PathBuf::from("/tmp")));
        let frozen = Registry::new()
            .register(register_with(cfg, assets, relays, inspection).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();

        let assets_prov = Singleton::new(f.assets.create().unwrap());
        let html = assets_prov
            .acquire()
            .unwrap()
            .execute(AssetReadRequest {
                path: "/index.html".into(),
            })
            .unwrap();
        assert_eq!(html.bytes, b"<!doctype html>");

        let relay_prov = Transient::new(f.relays);
        let resp = relay_prov
            .acquire()
            .unwrap()
            .execute(RelayRequest {
                kind: RelayKind::Work,
                method: "GET".into(),
                path: "/v1/tasks".into(),
                body: Vec::new(),
            })
            .unwrap();
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, b"{\"tasks\":[]}");
    }
}
