//! Effect-free S2 bootstrap registrar and typed factories for `forge-design-forge`.

use crate::design_forge::model::DesignForgeError;
use crate::design_forge::policy::DesignForgeService;
#[cfg(feature = "http")]
use crate::design_forge::ports::UreqLlmClient;
use crate::design_forge::ports::{
    FsError, FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse, SystemFsClient,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};

pub const DESIGN_FORGE_GROUP: &str = "forge.design_forge.service";
pub const DESIGN_FORGE_BINDING: &str = "forge.design_forge.service.factory";

/// Validated startup configuration for `forge-design-forge`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesignForgeConfig {
    pub api_url: String,
    pub slots_url: String,
    pub model: String,
    pub max_tokens: usize,
    pub warn_secs: u64,
    pub abort_secs: u64,
    pub erase_timeout_secs: u64,
}

impl Default for DesignForgeConfig {
    fn default() -> Self {
        Self {
            api_url: "http://127.0.0.1:8080/v1/chat/completions".to_string(),
            slots_url: "http://127.0.0.1:8080/slots".to_string(),
            model: "qwen2.5-coder-7b-instruct-q4_k_m.gguf".to_string(),
            max_tokens: 1400,
            warn_secs: 60,
            abort_secs: 120,
            erase_timeout_secs: 5,
        }
    }
}

impl DesignForgeConfig {
    /// Validate configuration syntax and timing invariants without performing any I/O.
    pub fn validate(&self) -> Result<(), DesignForgeError> {
        if !(self.api_url.starts_with("http://") || self.api_url.starts_with("https://")) {
            return Err(DesignForgeError::Config(
                "api_url must use http:// or https://".into(),
            ));
        }
        if !(self.slots_url.starts_with("http://") || self.slots_url.starts_with("https://")) {
            return Err(DesignForgeError::Config(
                "slots_url must use http:// or https://".into(),
            ));
        }
        if self.model.trim().is_empty() {
            return Err(DesignForgeError::Config("model must not be empty".into()));
        }
        if self.max_tokens == 0 || self.max_tokens > 32_768 {
            return Err(DesignForgeError::Config(
                "max_tokens must be between 1 and 32768".into(),
            ));
        }
        if self.warn_secs == 0 || self.abort_secs <= self.warn_secs {
            return Err(DesignForgeError::Config(
                "abort_secs must be greater than positive warn_secs".into(),
            ));
        }
        if self.erase_timeout_secs == 0 {
            return Err(DesignForgeError::Config(
                "erase_timeout_secs must be positive".into(),
            ));
        }
        Ok(())
    }
}

/// Factory building a `DesignForgeService<F, L>` over selected `IoClient` ports.
#[derive(Clone, Debug)]
pub struct DesignForgeServiceFactory<F, L> {
    config: DesignForgeConfig,
    fs: F,
    llm: L,
}

impl<F, L> DesignForgeServiceFactory<F, L>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    pub fn new(config: DesignForgeConfig, fs: F, llm: L) -> Self {
        Self { config, fs, llm }
    }

    /// Build a host-scoped `Singleton` provider after bootstrap freeze.
    pub fn into_singleton(self) -> Result<Singleton<DesignForgeService<F, L>>, DesignForgeError> {
        Ok(Singleton::new(self.create()?))
    }

    /// Wrap this factory in a `Transient` provider creating a fresh service per lease.
    pub fn into_transient(self) -> Transient<Self> {
        Transient::new(self)
    }
}

impl<F, L> Factory<DesignForgeService<F, L>> for DesignForgeServiceFactory<F, L>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    type Error = DesignForgeError;

    fn create(&self) -> Result<DesignForgeService<F, L>, Self::Error> {
        Ok(DesignForgeService::new(
            self.config.clone(),
            self.fs.clone(),
            self.llm.clone(),
        ))
    }
}

/// Generic factory group returned by `Frozen::into_factories()`.
#[derive(Clone, Debug)]
pub struct GenericDesignForgeFactories<F, L> {
    pub service: DesignForgeServiceFactory<F, L>,
}

/// Production factory group type alias (requires the `http` feature).
#[cfg(feature = "http")]
pub type DesignForgeFactories = GenericDesignForgeFactories<SystemFsClient, UreqLlmClient>;

/// Production factory group placeholder when `http` is disabled (library-only consumers).
#[cfg(not(feature = "http"))]
pub type DesignForgeFactories<L> = GenericDesignForgeFactories<SystemFsClient, L>;

/// Stage a custom `IoClient`-backed `forge-design-forge` factory group (effect-free).
pub fn register_design_forge_with<F, L>(
    config: DesignForgeConfig,
    fs: F,
    llm: L,
) -> Result<PreparedGroup<GenericDesignForgeFactories<F, L>>, DesignForgeError>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        DESIGN_FORGE_GROUP,
        &[DESIGN_FORGE_BINDING],
        &[],
        GenericDesignForgeFactories {
            service: DesignForgeServiceFactory::new(config, fs, llm),
        },
    )
    .map_err(|e: RegistrationError| DesignForgeError::Config(e.to_string()))
}

/// Stage the production `SystemFsClient` + `UreqLlmClient` group (effect-free).
#[cfg(feature = "http")]
pub fn register_design_forge(
    config: DesignForgeConfig,
) -> Result<PreparedGroup<DesignForgeFactories>, DesignForgeError> {
    register_design_forge_with(config, SystemFsClient, UreqLlmClient)
}

/// Ensure `InstanceProvider` stays wired and usable for callers.
pub fn acquire_and_assemble<P, F, L>(
    provider: &P,
    design_dir: &std::path::Path,
    target: &str,
) -> Result<String, DesignForgeError>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError>,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError>,
    P: InstanceProvider<DesignForgeService<F, L>, Error = DesignForgeError>,
{
    let lease = provider.acquire()?;
    lease.assemble(design_dir, target)
}
