//! Standard `boot` module for `forge-jenkins`.
//!
//! Unifies `client.rs` and `http.rs` registration, exposes typed `IoClient`
//! boundaries for loopback event dispatch (`emitter.rs`) and configuration
//! filesystem reads (`config.rs` / `emit_tool.rs` / `provisioning.rs`), owns
//! the `forge.jenkins.store` binding constant, and provides in-memory test
//! doubles under `boot::memory`.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

#[cfg(feature = "http")]
use crate::client::Client;
use crate::client::{
    ClientFactory, Config as ClientConfig, Credentials, Error as ClientError, HttpRequest,
    HttpResponse, Limits, TransportError,
};
use crate::emitter::{
    DispatchConnection, JenkinsEmitterError, TcpDispatchConnection, LOOPBACK_HOSTS,
};
#[cfg(feature = "http")]
use crate::http::{HttpClientFactory, HttpFactory, HttpTransport};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};
use std::time::Duration;

pub const GROUP_ID: &str = "forge.jenkins";
pub const HTTP_BINDING: &str = "forge.jenkins.http";
pub const CLIENT_BINDING: &str = "forge.jenkins.client";
pub const EMITTER_BINDING: &str = "forge.jenkins.emitter";
pub const PROVISIONING_BINDING: &str = "forge.jenkins.provisioning";

/// Upstream store binding owned by `forge-jenkins` and provided by
/// `forge-postgres` (or `boot::memory` in tests).
pub const STORE_BINDING: &str = "forge.jenkins.store";

/// Prepared loopback dispatch HTTP POST request for `emitter.rs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchIoRequest {
    pub path: String,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

/// Typed response from a loopback dispatch POST.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchIoResponse {
    pub status: i64,
    pub body: Vec<u8>,
}

/// Production loopback TCP dispatch `IoClient` delegating to `TcpDispatchConnection`.
#[derive(Clone, Debug)]
pub struct TcpDispatchIoClient {
    host: String,
    port: u16,
    timeout: Duration,
}

impl TcpDispatchIoClient {
    pub fn new(host: String, port: u16, timeout: Duration) -> Self {
        Self {
            host,
            port,
            timeout,
        }
    }
}

impl IoClient for TcpDispatchIoClient {
    type Request = DispatchIoRequest;
    type Response = DispatchIoResponse;
    type Error = JenkinsEmitterError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut conn = TcpDispatchConnection::connect(&self.host, self.port, self.timeout)?;
        let (status, body) = conn.post(&request.path, &request.body, &request.headers)?;
        Ok(DispatchIoResponse { status, body })
    }
}

/// Prepared filesystem read request for Jenkins config/provisioning tools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JenkinsFsRequest {
    ReadFile(PathBuf),
}

/// Typed filesystem response for Jenkins config/provisioning tools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JenkinsFsResponse {
    Bytes(Vec<u8>),
}

/// Production filesystem `IoClient` for Jenkins config/provisioning files.
#[derive(Clone, Debug)]
pub struct SystemJenkinsFs {
    config_path: Option<PathBuf>,
}

impl SystemJenkinsFs {
    pub fn config_path(&self) -> Option<&std::path::Path> {
        self.config_path.as_deref()
    }
}

impl IoClient for SystemJenkinsFs {
    type Request = JenkinsFsRequest;
    type Response = JenkinsFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            JenkinsFsRequest::ReadFile(path) => std::fs::read(&path)
                .map(JenkinsFsResponse::Bytes)
                .map_err(|err| BootError::Construction(format!("read {}: {err}", path.display()))),
        }
    }
}

/// Pure startup configuration for `forge-jenkins`.
#[derive(Clone, Debug)]
pub struct Config {
    pub client: ClientConfig,
    pub credentials: Credentials,
    pub emitter_host: String,
    pub emitter_port: u16,
    pub emitter_timeout: Duration,
    pub config_path: Option<PathBuf>,
    pub require_store: bool,
}

impl Config {
    pub fn new(client: ClientConfig, credentials: Credentials) -> Self {
        Self {
            client,
            credentials,
            emitter_host: "127.0.0.1".to_string(),
            emitter_port: 18084,
            emitter_timeout: Duration::from_secs(5),
            config_path: None,
            require_store: false,
        }
    }

    pub fn with_config_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.config_path = Some(path.into());
        self
    }

    pub fn with_store_required(mut self, required: bool) -> Self {
        self.require_store = required;
        self
    }

    /// Pure validation: checks loopback emitter bounds and path invariants without I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        self.client
            .limits()
            .validate()
            .map_err(|e| BootError::Configuration(e.to_string()))?;
        if !LOOPBACK_HOSTS.contains(&self.emitter_host.as_str()) {
            return Err(BootError::Configuration(
                "emitter_host must be a loopback address".into(),
            ));
        }
        if self.emitter_port == 0 {
            return Err(BootError::Configuration(
                "emitter_port must be non-zero".into(),
            ));
        }
        if self.emitter_timeout.is_zero() || self.emitter_timeout > Duration::from_secs(60) {
            return Err(BootError::Configuration(
                "emitter_timeout must be within 1ms..=60s".into(),
            ));
        }
        if let Some(path) = &self.config_path {
            if !path.is_absolute()
                || path.as_os_str().is_empty()
                || path.components().any(|c| c == Component::ParentDir)
            {
                return Err(BootError::Configuration(
                    "config_path must be an absolute path without parent segments".into(),
                ));
            }
        }
        Ok(())
    }
}

/// Typed boot error preserving configuration, registration, and construction failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "jenkins configuration error: {msg}"),
            Self::Registration(err) => write!(f, "jenkins registration error: {err}"),
            Self::Construction(msg) => write!(f, "jenkins construction error: {msg}"),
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

/// 2-stage recipe for building a `Client<T>` over any bound HTTP transport `Factory`.
#[derive(Clone, Debug)]
pub struct ClientRecipe {
    config: ClientConfig,
    credentials: Credentials,
}

impl ClientRecipe {
    pub fn bind<F, T>(self, transport_factory: F) -> Result<ClientFactory<F, T>, BootError>
    where
        F: Factory<T, Error = ClientError>,
        T: IoClient<Request = HttpRequest, Response = HttpResponse, Error = TransportError>,
    {
        ClientFactory::new(self.config, self.credentials, transport_factory)
            .map_err(|e| BootError::Configuration(e.to_string()))
    }
}

/// Repeatable `Factory` for `TcpDispatchIoClient`.
#[derive(Clone, Debug)]
pub struct EmitterFactory {
    host: String,
    port: u16,
    timeout: Duration,
}

impl Factory<TcpDispatchIoClient> for EmitterFactory {
    type Error = BootError;

    fn create(&self) -> Result<TcpDispatchIoClient, Self::Error> {
        Ok(TcpDispatchIoClient::new(
            self.host.clone(),
            self.port,
            self.timeout,
        ))
    }
}

/// Repeatable `Factory` for `SystemJenkinsFs`.
///
/// If `config_path` is set, verifies it exists on disk at `create()` time
/// (never during `register()`).
#[derive(Clone, Debug)]
pub struct ProvisioningFsFactory {
    config_path: Option<PathBuf>,
}

impl Factory<SystemJenkinsFs> for ProvisioningFsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemJenkinsFs, Self::Error> {
        if let Some(path) = &self.config_path {
            let meta = std::fs::symlink_metadata(path).map_err(|err| {
                BootError::Construction(format!(
                    "jenkins config_path {} unavailable: {err}",
                    path.display()
                ))
            })?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(BootError::Construction(format!(
                    "jenkins config_path {} must be a regular file",
                    path.display()
                )));
            }
        }
        Ok(SystemJenkinsFs {
            config_path: self.config_path.clone(),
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
#[derive(Clone)]
pub struct Factories {
    pub client: ClientRecipe,
    pub emitter: EmitterFactory,
    pub provisioning: ProvisioningFsFactory,
    #[cfg(feature = "http")]
    pub http: HttpFactory,
    pub limits: Limits,
}

/// Helper transport factory wrapping a cloneable `IoClient` transport double.
#[derive(Clone, Debug)]
pub struct InjectedTransportFactory<T> {
    transport: T,
}

impl<T: Clone> Factory<T> for InjectedTransportFactory<T> {
    type Error = ClientError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.transport.clone())
    }
}

/// Cohesive factory bundle for `boot::register_with` with uniform `Factory` impls.
pub struct ComponentFactories<T, E, F> {
    pub client: ClientFactory<InjectedTransportFactory<T>, T>,
    pub emitter: InjectedFactory<E>,
    pub provisioning: InjectedFactory<F>,
}

/// Effect-free production registrar for `forge-jenkins`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let limits = config.client.limits();
    #[cfg(feature = "http")]
    let http = HttpFactory::new(limits).map_err(|e| BootError::Configuration(e.to_string()))?;
    let requires: &[&str] = if config.require_store {
        &[STORE_BINDING]
    } else {
        &[]
    };
    PreparedGroup::new(
        GROUP_ID,
        &[
            HTTP_BINDING,
            CLIENT_BINDING,
            EMITTER_BINDING,
            PROVISIONING_BINDING,
        ],
        requires,
        Factories {
            client: ClientRecipe {
                config: config.client,
                credentials: config.credentials,
            },
            emitter: EmitterFactory {
                host: config.emitter_host,
                port: config.emitter_port,
                timeout: config.emitter_timeout,
            },
            provisioning: ProvisioningFsFactory {
                config_path: config.config_path,
            },
            #[cfg(feature = "http")]
            http,
            limits,
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected transport, emitter, and FS doubles.
pub fn register_with<T, E, F>(
    config: Config,
    transport: T,
    emitter: E,
    fs: F,
) -> Result<PreparedGroup<ComponentFactories<T, E, F>>, BootError>
where
    T: IoClient<Request = HttpRequest, Response = HttpResponse, Error = TransportError> + Clone,
    E: IoClient<
            Request = DispatchIoRequest,
            Response = DispatchIoResponse,
            Error = JenkinsEmitterError,
        > + Clone,
    F: IoClient<Request = JenkinsFsRequest, Response = JenkinsFsResponse, Error = BootError>
        + Clone,
{
    config.validate()?;
    let client_factory = ClientFactory::new(
        config.client,
        config.credentials,
        InjectedTransportFactory { transport },
    )
    .map_err(|e| BootError::Configuration(e.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            HTTP_BINDING,
            CLIENT_BINDING,
            EMITTER_BINDING,
            PROVISIONING_BINDING,
        ],
        &[],
        ComponentFactories {
            client: client_factory,
            emitter: InjectedFactory { value: emitter },
            provisioning: InjectedFactory { value: fs },
        },
    )
    .map_err(BootError::Registration)
}

/// Backward-compatible alias for `crate::client::register`.
pub fn register_client<F, T>(
    config: ClientConfig,
    credentials: Credentials,
    transport_factory: F,
) -> Result<PreparedGroup<ClientFactory<F, T>>, ClientError>
where
    F: Factory<T, Error = ClientError>,
    T: IoClient<Request = HttpRequest, Response = HttpResponse, Error = TransportError>,
{
    crate::client::register(config, credentials, transport_factory)
}

/// Backward-compatible alias for `crate::http::register_http`.
#[cfg(feature = "http")]
pub fn register_http_client(
    config: ClientConfig,
    credentials: Credentials,
) -> Result<PreparedGroup<HttpClientFactory>, ClientError> {
    crate::http::register_http(config, credentials)
}

/// Convenience helper for creating a `Client<HttpTransport>` from frozen `Factories`.
#[cfg(feature = "http")]
pub fn build_http_client(factories: Factories) -> Result<Client<HttpTransport>, BootError> {
    let client_factory = factories.client.bind(factories.http)?;
    client_factory
        .create()
        .map_err(|e| BootError::Construction(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryJenkinsFs, MemorySeed, StubConnection, StubTransport};
    use crate::Request;
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};

    fn sample_config() -> Config {
        Config::new(
            ClientConfig::new("http://127.0.0.1:18084").unwrap(),
            Credentials::new("jenkins-bot", "secret-token").unwrap(),
        )
    }

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let mut bad_cfg = sample_config();
        bad_cfg.emitter_host = "example.com".into();
        assert!(matches!(
            register(bad_cfg),
            Err(BootError::Configuration(_))
        ));

        let cfg = sample_config().with_config_path("/nonexistent/forge-jenkins-config.json");
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), factories) = frozen.into_factories();
        let err = factories
            .provisioning
            .create()
            .expect_err("create fails on missing config_path");
        assert!(matches!(err, BootError::Construction(_)));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register(sample_config()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(sample_config()).unwrap())
            .expect_err("duplicate jenkins group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.jenkins.conflict", &[CLIENT_BINDING], &[], ()).unwrap(),
            )
            .expect_err("binding conflict rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: CLIENT_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        assert_eq!(conflict.original().group_count(), 1);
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
        let cfg = sample_config().with_store_required(true);
        let missing = Registry::new()
            .register(register(cfg.clone()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing store binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, binding }
                if group == GROUP_ID && binding == STORE_BINDING
        ));

        let misordered = Registry::new()
            .register(register(cfg).unwrap())
            .unwrap()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered store group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let transport = StubTransport::json(
            200,
            r#"{"useSecurity":true,"numExecutors":2}"#,
            Some("2.492"),
        );
        let emitter = StubConnection::ok(200, b"{\"accepted\":true}");
        let fs = MemoryJenkinsFs::new();
        fs.seed("/etc/forge/jenkins.json", b"{\"owner\":\"leonardo\"}");

        let frozen = Registry::new()
            .register(register_with(sample_config(), transport, emitter, fs).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), factories) = frozen.into_factories();

        let client_provider = Singleton::new(factories.client.create().unwrap());
        let resp = client_provider
            .acquire()
            .unwrap()
            .execute(Request::Controller)
            .unwrap();
        assert!(matches!(resp, crate::Response::Controller(info) if info.num_executors == 2));

        let emitter_provider = Transient::new(factories.emitter);
        let post = emitter_provider
            .acquire()
            .unwrap()
            .execute(DispatchIoRequest {
                path: "/v1/dispatch".into(),
                body: b"{}".to_vec(),
                headers: vec![],
            })
            .unwrap();
        assert_eq!(post.status, 200);

        let fs_provider = Singleton::new(factories.provisioning.create().unwrap());
        let bytes = fs_provider
            .acquire()
            .unwrap()
            .execute(JenkinsFsRequest::ReadFile(PathBuf::from(
                "/etc/forge/jenkins.json",
            )))
            .unwrap();
        assert!(matches!(bytes, JenkinsFsResponse::Bytes(b) if !b.is_empty()));
    }
}
