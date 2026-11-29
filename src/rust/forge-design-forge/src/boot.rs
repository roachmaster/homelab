//! Standard `boot` module for `forge-design-forge`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, LLM, and `DesignForgeService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

use crate::assembly::{DesignForgeConfig, DesignForgeServiceFactory};
use crate::policy::DesignForgeService;
#[cfg(feature = "http")]
use crate::ports::UreqLlmClient;
use crate::ports::{
    FsError, FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse, SystemFsClient,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;

pub const GROUP_ID: &str = "forge.design_forge";
pub const FS_BINDING: &str = "forge.design_forge.fs";
pub const LLM_BINDING: &str = "forge.design_forge.llm";
pub const SERVICE_BINDING: &str = "forge.design_forge.service";

/// Pure startup configuration for `forge-design-forge`.
pub type Config = DesignForgeConfig;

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
            Self::Configuration(msg) => write!(f, "design-forge configuration error: {msg}"),
            Self::Registration(err) => write!(f, "design-forge registration error: {err}"),
            Self::Construction(msg) => write!(f, "design-forge construction error: {msg}"),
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

/// Repeatable `Factory` for `SystemFsClient`.
#[derive(Clone, Copy, Debug, Default)]
pub struct FsFactory;

impl Factory<SystemFsClient> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemFsClient, Self::Error> {
        Ok(SystemFsClient)
    }
}

/// Repeatable `Factory` for `UreqLlmClient` (requires `http` feature).
#[cfg(feature = "http")]
#[derive(Clone, Copy, Debug, Default)]
pub struct LlmFactory;

#[cfg(feature = "http")]
impl Factory<UreqLlmClient> for LlmFactory {
    type Error = BootError;

    fn create(&self) -> Result<UreqLlmClient, Self::Error> {
        Ok(UreqLlmClient)
    }
}

/// Repeatable `Factory` for `DesignForgeService<F, L>` returning `BootError`.
#[derive(Clone, Debug)]
pub struct ServiceFactory<F, L> {
    inner: DesignForgeServiceFactory<F, L>,
}

impl<F, L> ServiceFactory<F, L>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    pub fn new(config: Config, fs: F, llm: L) -> Self {
        Self {
            inner: DesignForgeServiceFactory::new(config, fs, llm),
        }
    }
}

impl<F, L> Factory<DesignForgeService<F, L>> for ServiceFactory<F, L>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<DesignForgeService<F, L>, Self::Error> {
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

/// Cohesive production factory bundle returned by `boot::register` (`http` feature).
#[cfg(feature = "http")]
#[derive(Clone, Debug)]
pub struct Factories {
    pub fs: FsFactory,
    pub llm: LlmFactory,
    pub service: ServiceFactory<SystemFsClient, UreqLlmClient>,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F, L> {
    pub fs: InjectedFactory<F>,
    pub llm: InjectedFactory<L>,
    pub service: ServiceFactory<F, L>,
}

/// Effect-free production registrar for `forge-design-forge` (`http` feature).
#[cfg(feature = "http")]
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[FS_BINDING, LLM_BINDING, SERVICE_BINDING],
        &[],
        Factories {
            fs: FsFactory,
            llm: LlmFactory,
            service: ServiceFactory::new(config, SystemFsClient, UreqLlmClient),
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected FS and LLM `IoClient` doubles.
pub fn register_with<F, L>(
    config: Config,
    fs: F,
    llm: L,
) -> Result<PreparedGroup<GenericFactories<F, L>>, BootError>
where
    F: IoClient<Request = FsRequest, Response = FsResponse, Error = FsError> + Clone,
    L: IoClient<Request = LlmRequest, Response = LlmResponse, Error = LlmError> + Clone,
{
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[FS_BINDING, LLM_BINDING, SERVICE_BINDING],
        &[],
        GenericFactories {
            fs: InjectedFactory { value: fs.clone() },
            llm: InjectedFactory { value: llm.clone() },
            service: ServiceFactory::new(config, fs, llm),
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    //! In-memory doubles for `forge-design-forge::boot`.

    use super::{BootError, FS_BINDING, LLM_BINDING, SERVICE_BINDING};
    use crate::ports::{FsError, FsRequest, FsResponse, LlmError, LlmRequest, LlmResponse};
    use forge_core::bootstrap::PreparedGroup;
    use forge_core::io_client::IoClient;
    use forge_core::provider::Factory;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.design_forge.memory";

    /// In-memory `FsRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct MemoryFsClient {
        files: Arc<Mutex<BTreeMap<PathBuf, String>>>,
    }

    impl MemoryFsClient {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn seed(&self, path: impl Into<PathBuf>, content: impl Into<String>) {
            self.files
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(path.into(), content.into());
        }
    }

    impl IoClient for MemoryFsClient {
        type Request = FsRequest;
        type Response = FsResponse;
        type Error = FsError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                FsRequest::ListDir(dir) => {
                    let mut names: Vec<String> = files
                        .keys()
                        .filter_map(|p| {
                            if p.parent() == Some(dir.as_path()) {
                                p.file_name().and_then(|n| n.to_str()).map(str::to_string)
                            } else {
                                None
                            }
                        })
                        .collect();
                    names.sort();
                    names.dedup();
                    Ok(FsResponse::Entries(names))
                }
                FsRequest::ReadText(path) => files
                    .get(&path)
                    .cloned()
                    .map(FsResponse::Text)
                    .ok_or_else(|| FsError(format!("missing {}", path.display()))),
                FsRequest::WriteText { path, content } => {
                    files.insert(path, content);
                    Ok(FsResponse::Unit)
                }
                FsRequest::AppendText { path, content } => {
                    files.entry(path).or_default().push_str(&content);
                    Ok(FsResponse::Unit)
                }
                FsRequest::CreateDirAll(_) => Ok(FsResponse::Unit),
                FsRequest::Exists(path) => Ok(FsResponse::Bool(files.contains_key(&path))),
            }
        }
    }

    /// In-memory `LlmRequest` `IoClient` double.
    #[derive(Clone, Debug)]
    pub struct MemoryLlmClient {
        reply: String,
    }

    impl MemoryLlmClient {
        pub fn returning(reply: impl Into<String>) -> Self {
            Self {
                reply: reply.into(),
            }
        }
    }

    impl Default for MemoryLlmClient {
        fn default() -> Self {
            Self::returning("pub fn stub() {}")
        }
    }

    impl IoClient for MemoryLlmClient {
        type Request = LlmRequest;
        type Response = LlmResponse;
        type Error = LlmError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            match request {
                LlmRequest::ChatCompletion { .. } => Ok(LlmResponse::Completion {
                    content: self.reply.clone(),
                    finish_reason: Some("stop".into()),
                    elapsed_secs: 0.01,
                }),
                LlmRequest::EraseSlot { .. } => Ok(LlmResponse::SlotErased {
                    http_status: Some(200),
                    body: String::new(),
                }),
            }
        }
    }

    #[derive(Clone, Default, Debug)]
    pub struct MemorySeed {
        pub fs: MemoryFsClient,
        pub llm: MemoryLlmClient,
    }

    #[derive(Clone, Debug)]
    pub struct MemoryFactory<T>(T);

    impl<T: Clone> Factory<T> for MemoryFactory<T> {
        type Error = BootError;

        fn create(&self) -> Result<T, Self::Error> {
            Ok(self.0.clone())
        }
    }

    #[derive(Clone, Debug)]
    pub struct MemoryFactories {
        pub fs: MemoryFactory<MemoryFsClient>,
        pub llm: MemoryFactory<MemoryLlmClient>,
    }

    /// Stage in-memory doubles for `forge-design-forge` (`requires: &[]`).
    pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
        PreparedGroup::new(
            MEMORY_GROUP_ID,
            &[FS_BINDING, LLM_BINDING, SERVICE_BINDING],
            &[],
            MemoryFactories {
                fs: MemoryFactory(seed.fs),
                llm: MemoryFactory(seed.llm),
            },
        )
        .map_err(BootError::Registration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryFsClient, MemoryLlmClient, MemorySeed};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton};
    use std::path::PathBuf;

    // Conformance Test 1: register_with() validates purely with zero I/O
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config {
            api_url: "ftp://invalid".into(),
            ..Config::default()
        };
        assert!(matches!(
            register_with(bad, MemoryFsClient::new(), MemoryLlmClient::default()),
            Err(BootError::Configuration(_))
        ));

        let dead = Config {
            api_url: "http://127.0.0.1:1/v1/chat/completions".into(),
            ..Config::default()
        };
        let group = register_with(dead, MemoryFsClient::new(), MemoryLlmClient::default())
            .expect("register succeeds without connecting");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        let fs = f.fs.create().unwrap();
        assert!(fs
            .execute(FsRequest::ReadText(PathBuf::from("/missing.md")))
            .is_err());
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(
                register_with(
                    Config::default(),
                    MemoryFsClient::new(),
                    MemoryLlmClient::default(),
                )
                .unwrap(),
            )
            .unwrap();
        let dup = reg
            .register(
                register_with(
                    Config::default(),
                    MemoryFsClient::new(),
                    MemoryLlmClient::default(),
                )
                .unwrap(),
            )
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.design_forge.conflict", &[SERVICE_BINDING], &[], ())
                    .unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: SERVICE_BINDING.into(),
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

    // Conformance Test 3: downstream consumer requiring design-forge bindings fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.design_forge.test_consumer",
                &["forge.design_forge.test_consumer.out"],
                &[SERVICE_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing service binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { .. }
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(
                register_with(
                    Config::default(),
                    MemoryFsClient::new(),
                    MemoryLlmClient::default(),
                )
                .unwrap(),
            )
            .unwrap()
            .freeze()
            .expect_err("misordered design-forge group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let fs = MemoryFsClient::new();
        fs.seed("/design/card.md", "# Card\n");
        let llm = MemoryLlmClient::returning("pub fn ok() {}");

        let frozen = Registry::new()
            .register(register_with(Config::default(), fs, llm).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();
        let fs_prov = Singleton::new(f.fs.create().unwrap());
        let text = fs_prov
            .acquire()
            .unwrap()
            .execute(FsRequest::ReadText(PathBuf::from("/design/card.md")))
            .unwrap();
        assert_eq!(text, FsResponse::Text("# Card\n".into()));

        let svc_prov = Singleton::new(f.service.create().unwrap());
        let _svc = svc_prov.acquire().unwrap();

        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
