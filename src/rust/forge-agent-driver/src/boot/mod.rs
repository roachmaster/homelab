//! Standard `boot` module for `forge-agent-driver`.
//!
//! Exports `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` ports wrapping `benchmark` (fixture/HTTP) and
//! `command_policy` (fixed command grammar execution), repeatable `Factory`
//! impls, effect-free `register` / `register_with`, and `boot::memory` doubles.

use crate::benchmark::{self, Case, Forge};
use crate::command_policy::{self, ExecuteError};
use forge_clients::boot::{FacadeProvider, FACADE_BINDING};
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::Value;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

pub const GROUP_ID: &str = "forge.agent_driver";
pub const BENCHMARK_BINDING: &str = "forge.agent_driver.benchmark";
pub const COMMAND_POLICY_BINDING: &str = "forge.agent_driver.command_policy";

/// Prepared request over the benchmark fixture/HTTP `IoClient` port.
#[derive(Clone, Debug, PartialEq)]
pub enum BenchmarkRequest {
    LoadCases {
        path: PathBuf,
    },
    ChatRequest {
        method: String,
        path: String,
        payload: Option<Value>,
    },
}

/// Typed response from the benchmark `IoClient` port.
#[derive(Clone, Debug)]
pub enum BenchmarkResponse {
    Cases(Vec<Case>),
    Json(Value),
}

/// Production benchmark `IoClient` backed by `benchmark::load_cases` and `Forge`.
#[derive(Clone, Debug)]
pub struct SystemBenchmarkClient {
    token_path: PathBuf,
    results_root: PathBuf,
}

impl SystemBenchmarkClient {
    pub fn new(token_path: PathBuf, results_root: PathBuf) -> Self {
        Self {
            token_path,
            results_root,
        }
    }

    pub fn token_path(&self) -> &std::path::Path {
        &self.token_path
    }

    pub fn results_root(&self) -> &std::path::Path {
        &self.results_root
    }
}

impl IoClient for SystemBenchmarkClient {
    type Request = BenchmarkRequest;
    type Response = BenchmarkResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            BenchmarkRequest::LoadCases { path } => benchmark::load_cases(&path)
                .map(BenchmarkResponse::Cases)
                .map_err(BootError::Construction),
            BenchmarkRequest::ChatRequest {
                method,
                path,
                payload,
            } => {
                let forge = Forge::new().map_err(|err| BootError::Construction(err.to_string()))?;
                forge
                    .request(&method, &path, payload.as_ref())
                    .map(BenchmarkResponse::Json)
                    .map_err(|err| BootError::Construction(err.to_string()))
            }
        }
    }
}

/// Prepared request over the fixed-grammar command-policy `IoClient` port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPolicyRequest {
    pub command: String,
    pub files: Vec<String>,
    pub directory: PathBuf,
    pub uid: u32,
    pub gid: u32,
}

/// Typed response from the command-policy `IoClient` port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPolicyResponse {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Production command-policy `IoClient` validating through `parse_command` and
/// executing through `command_policy::execute`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemCommandPolicyClient;

impl IoClient for SystemCommandPolicyClient {
    type Request = CommandPolicyRequest;
    type Response = CommandPolicyResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let pipeline = command_policy::parse_command(&request.command, &request.files)
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        let (exit_code, stdout, stderr) =
            command_policy::execute(&pipeline, &request.directory, request.uid, request.gid)
                .map_err(|err| match err {
                    ExecuteError::Timeout => BootError::Construction("command timed out".into()),
                    ExecuteError::Io(io) => BootError::Construction(io.to_string()),
                })?;
        Ok(CommandPolicyResponse {
            exit_code,
            stdout,
            stderr,
        })
    }
}

/// Pure startup configuration for `forge-agent-driver`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub token_path: PathBuf,
    pub results_root: PathBuf,
    pub lock_path: PathBuf,
    pub endpoint: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            token_path: PathBuf::from(benchmark::TOKEN_PATH),
            results_root: PathBuf::from(benchmark::RESULTS_PATH),
            lock_path: PathBuf::from(benchmark::LOCK_PATH),
            endpoint: "http://127.0.0.1:18082".into(),
        }
    }
}

impl Config {
    pub fn new(token_path: impl Into<PathBuf>, results_root: impl Into<PathBuf>) -> Self {
        Self {
            token_path: token_path.into(),
            results_root: results_root.into(),
            ..Self::default()
        }
    }

    /// Pure configuration validation without filesystem or network I/O.
    pub fn validate(&self) -> Result<(), BootError> {
        for (label, path) in [
            ("token_path", &self.token_path),
            ("results_root", &self.results_root),
            ("lock_path", &self.lock_path),
        ] {
            if !path.is_absolute()
                || path.as_os_str().is_empty()
                || path.components().any(|c| c == Component::ParentDir)
            {
                return Err(BootError::Configuration(format!(
                    "{label} must be an absolute path without parent segments"
                )));
            }
        }
        if !(self.endpoint.starts_with("http://") || self.endpoint.starts_with("https://")) {
            return Err(BootError::Configuration(
                "endpoint must start with http:// or https://".into(),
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
            Self::Configuration(msg) => write!(f, "agent-driver configuration error: {msg}"),
            Self::Registration(err) => write!(f, "agent-driver registration error: {err}"),
            Self::Construction(msg) => write!(f, "agent-driver construction error: {msg}"),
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

/// Repeatable `Factory` for `SystemBenchmarkClient`.
///
/// Validates `token_path` readability only at `create()`, never at `register()`.
#[derive(Clone, Debug)]
pub struct BenchmarkFactory {
    token_path: PathBuf,
    results_root: PathBuf,
}

impl Factory<SystemBenchmarkClient> for BenchmarkFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemBenchmarkClient, Self::Error> {
        let token = std::fs::read_to_string(&self.token_path).map_err(|err| {
            BootError::Construction(format!(
                "token_path {} unavailable: {err}",
                self.token_path.display()
            ))
        })?;
        if token.trim().is_empty() {
            return Err(BootError::Construction("local Forge token is empty".into()));
        }
        Ok(SystemBenchmarkClient::new(
            self.token_path.clone(),
            self.results_root.clone(),
        ))
    }
}

/// Repeatable `Factory` for `SystemCommandPolicyClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommandPolicyFactory;

impl Factory<SystemCommandPolicyClient> for CommandPolicyFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemCommandPolicyClient, Self::Error> {
        Ok(SystemCommandPolicyClient)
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
    pub benchmark: BenchmarkFactory,
    pub command_policy: CommandPolicyFactory,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<B, P> {
    pub benchmark: InjectedFactory<B>,
    pub command_policy: InjectedFactory<P>,
}

/// Effect-free production registrar for `forge-agent-driver`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[BENCHMARK_BINDING, COMMAND_POLICY_BINDING],
        &[],
        Factories {
            benchmark: BenchmarkFactory {
                token_path: config.token_path,
                results_root: config.results_root,
            },
            command_policy: CommandPolicyFactory,
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected benchmark and command-policy doubles.
pub fn register_with<B, P>(
    config: Config,
    benchmark: B,
    command_policy: P,
) -> Result<PreparedGroup<GenericFactories<B, P>>, BootError>
where
    B: IoClient<Request = BenchmarkRequest, Response = BenchmarkResponse, Error = BootError>
        + Clone,
    P: IoClient<
            Request = CommandPolicyRequest,
            Response = CommandPolicyResponse,
            Error = BootError,
        > + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[BENCHMARK_BINDING, COMMAND_POLICY_BINDING],
        &[],
        GenericFactories {
            benchmark: InjectedFactory { value: benchmark },
            command_policy: InjectedFactory {
                value: command_policy,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Facade-backed `CommandPolicyRequest` `IoClient`.
#[derive(Clone, Debug)]
pub struct FacadeCommandPolicyClient {
    facade: FacadeProvider,
}

impl FacadeCommandPolicyClient {
    pub fn new(facade: FacadeProvider) -> Self {
        Self { facade }
    }
}

impl IoClient for FacadeCommandPolicyClient {
    type Request = CommandPolicyRequest;
    type Response = CommandPolicyResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let pipeline = command_policy::parse_command(&request.command, &request.files)
            .map_err(|err| BootError::Configuration(err.to_string()))?;
        let (exit_code, stdout, stderr) = command_policy::execute_with_facade(
            &self.facade,
            &pipeline,
            &request.directory,
            request.uid,
            request.gid,
        )
        .map_err(|err| match err {
            ExecuteError::Timeout => BootError::Construction("command timed out".into()),
            ExecuteError::Io(io) => BootError::Construction(io.to_string()),
        })?;
        Ok(CommandPolicyResponse {
            exit_code,
            stdout,
            stderr,
        })
    }
}

/// Facade-bound factory bundle returned by [`register_with_facade`].
#[derive(Clone, Debug)]
pub struct FacadeFactories {
    pub benchmark: BenchmarkFactory,
}

impl FacadeFactories {
    pub fn bind_command_policy(&self, facade: FacadeProvider) -> FacadeCommandPolicyClient {
        FacadeCommandPolicyClient::new(facade)
    }
}

/// Effect-free facade registrar requiring `forge.clients.facade` and `forge.clients.process`
/// at `Registry::freeze()`.
pub fn register_with_facade(config: Config) -> Result<PreparedGroup<FacadeFactories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[BENCHMARK_BINDING, COMMAND_POLICY_BINDING],
        &[FACADE_BINDING, CLIENT_PROCESS_BINDING],
        FacadeFactories {
            benchmark: BenchmarkFactory {
                token_path: config.token_path,
                results_root: config.results_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

#[cfg(test)]
mod tests;
