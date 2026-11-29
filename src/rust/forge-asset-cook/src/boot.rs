//! Standard `boot` module for `forge-asset-cook`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, rasterizer process, and `AssetCookService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

use crate::assembly::{AssetCookConfig, AssetCookFactory, AssetCookService};
use crate::error::CookError;
use crate::ports::{
    AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse, SystemAssetFs,
};
use crate::process::SystemRasterProcess;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

pub const GROUP_ID: &str = "forge.asset_cook";
pub const FS_BINDING: &str = "forge.asset_cook.fs";
pub const PROCESS_BINDING: &str = "forge.asset_cook.process";
pub const SERVICE_BINDING: &str = "forge.asset_cook.service";

/// Pure startup configuration for `forge-asset-cook`.
pub type Config = AssetCookConfig;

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
            Self::Configuration(msg) => write!(f, "asset-cook configuration error: {msg}"),
            Self::Registration(err) => write!(f, "asset-cook registration error: {err}"),
            Self::Construction(msg) => write!(f, "asset-cook construction error: {msg}"),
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

/// Repeatable `Factory` for `SystemAssetFs`.
///
/// Validates `repo_root` exists as a directory only at `create()`, never at `register()`.
#[derive(Clone, Debug)]
pub struct FsFactory {
    repo_root: PathBuf,
}

impl Factory<SystemAssetFs> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemAssetFs, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.repo_root).map_err(|err| {
            BootError::Construction(format!(
                "repo_root {} unavailable: {err}",
                self.repo_root.display()
            ))
        })?;
        if !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "repo_root {} must be a directory",
                self.repo_root.display()
            )));
        }
        Ok(SystemAssetFs)
    }
}

/// Repeatable `Factory` for `SystemRasterProcess`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessFactory;

impl Factory<SystemRasterProcess> for ProcessFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemRasterProcess, Self::Error> {
        Ok(SystemRasterProcess)
    }
}

/// Repeatable `Factory` for `AssetCookService<F, P>` returning `BootError`.
#[derive(Clone, Debug)]
pub struct ServiceFactory<F, P> {
    inner: AssetCookFactory<F, P>,
}

impl<F, P> ServiceFactory<F, P>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError> + Clone,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>
        + Clone,
{
    pub fn new(config: Config, fs: F, process: P) -> Self {
        Self {
            inner: AssetCookFactory::new(config, fs, process),
        }
    }
}

impl<F, P> Factory<AssetCookService<F, P>> for ServiceFactory<F, P>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError> + Clone,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>
        + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<AssetCookService<F, P>, Self::Error> {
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

/// Cohesive production factory bundle returned by `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub fs: FsFactory,
    pub process: ProcessFactory,
    pub service: ServiceFactory<SystemAssetFs, SystemRasterProcess>,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F, P> {
    pub fs: InjectedFactory<F>,
    pub process: InjectedFactory<P>,
    pub service: ServiceFactory<F, P>,
}

/// Effect-free production registrar for `forge-asset-cook`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    let repo_root = config.repo_root.clone();
    PreparedGroup::new(
        GROUP_ID,
        &[FS_BINDING, PROCESS_BINDING, SERVICE_BINDING],
        &[],
        Factories {
            fs: FsFactory { repo_root },
            process: ProcessFactory,
            service: ServiceFactory::new(config, SystemAssetFs, SystemRasterProcess),
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected FS and process `IoClient` doubles.
pub fn register_with<F, P>(
    config: Config,
    fs: F,
    process: P,
) -> Result<PreparedGroup<GenericFactories<F, P>>, BootError>
where
    F: IoClient<Request = AssetFsRequest, Response = AssetFsResponse, Error = CookError> + Clone,
    P: IoClient<Request = RasterProcRequest, Response = RasterProcResponse, Error = CookError>
        + Clone,
{
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[FS_BINDING, PROCESS_BINDING, SERVICE_BINDING],
        &[],
        GenericFactories {
            fs: InjectedFactory { value: fs.clone() },
            process: InjectedFactory {
                value: process.clone(),
            },
            service: ServiceFactory::new(config, fs, process),
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    //! In-memory doubles for `forge-asset-cook::boot`.

    use super::{BootError, FS_BINDING, PROCESS_BINDING, SERVICE_BINDING};
    use crate::error::CookError;
    use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest, RasterProcResponse};
    use forge_core::bootstrap::PreparedGroup;
    use forge_core::io_client::IoClient;
    use forge_core::provider::Factory;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.asset_cook.memory";

    /// In-memory `AssetFsRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct MemoryAssetFs {
        files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    }

    impl MemoryAssetFs {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn seed(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
            self.files
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(path.into(), bytes.into());
        }
    }

    impl IoClient for MemoryAssetFs {
        type Request = AssetFsRequest;
        type Response = AssetFsResponse;
        type Error = CookError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                AssetFsRequest::ReadBytes(p) => files
                    .get(&p)
                    .cloned()
                    .map(AssetFsResponse::Bytes)
                    .ok_or_else(|| CookError::Io(format!("missing {}", p.display()))),
                AssetFsRequest::WriteBytes { path, bytes } => {
                    files.insert(path, bytes);
                    Ok(AssetFsResponse::Unit)
                }
                AssetFsRequest::CopyFile { from, to } => {
                    let bytes = files
                        .get(&from)
                        .cloned()
                        .ok_or_else(|| CookError::Io(format!("missing {}", from.display())))?;
                    files.insert(to, bytes);
                    Ok(AssetFsResponse::Unit)
                }
                AssetFsRequest::CreateDirAll(_)
                | AssetFsRequest::SymlinkDir { .. }
                | AssetFsRequest::RemoveDir(_)
                | AssetFsRequest::RemoveDirAll(_) => Ok(AssetFsResponse::Unit),
                AssetFsRequest::ListDir(dir) => {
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
                    Ok(AssetFsResponse::Entries(names))
                }
                AssetFsRequest::IsDir(_) | AssetFsRequest::IsSymlink(_) => {
                    Ok(AssetFsResponse::Bool(false))
                }
                AssetFsRequest::Exists(p) => Ok(AssetFsResponse::Bool(files.contains_key(&p))),
                AssetFsRequest::ReadLink(p) => Ok(AssetFsResponse::Path(p)),
                AssetFsRequest::Rename { from, to } => {
                    if let Some(b) = files.remove(&from) {
                        files.insert(to, b);
                    }
                    Ok(AssetFsResponse::Unit)
                }
                AssetFsRequest::CreateTempDir { parent, prefix } => {
                    Ok(AssetFsResponse::Path(parent.join(prefix)))
                }
                AssetFsRequest::ResolveExecutable(name) => {
                    Ok(AssetFsResponse::OptionalPath(Some(PathBuf::from(name))))
                }
            }
        }
    }

    /// In-memory `RasterProcRequest` `IoClient` double.
    #[derive(Clone, Debug)]
    pub struct MemoryRasterProcess {
        stdout: String,
    }

    impl MemoryRasterProcess {
        pub fn ok(stdout: impl Into<String>) -> Self {
            Self {
                stdout: stdout.into(),
            }
        }
    }

    impl Default for MemoryRasterProcess {
        fn default() -> Self {
            Self::ok("")
        }
    }

    impl IoClient for MemoryRasterProcess {
        type Request = RasterProcRequest;
        type Response = RasterProcResponse;
        type Error = CookError;

        fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
            Ok(RasterProcResponse {
                exit_code: 0,
                stdout: self.stdout.clone(),
                stderr: String::new(),
            })
        }
    }

    #[derive(Clone, Default, Debug)]
    pub struct MemorySeed {
        pub fs: MemoryAssetFs,
        pub process: MemoryRasterProcess,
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
        pub fs: MemoryFactory<MemoryAssetFs>,
        pub process: MemoryFactory<MemoryRasterProcess>,
    }

    /// Stage in-memory doubles for `forge-asset-cook` (`requires: &[]`).
    pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
        PreparedGroup::new(
            MEMORY_GROUP_ID,
            &[FS_BINDING, PROCESS_BINDING, SERVICE_BINDING],
            &[],
            MemoryFactories {
                fs: MemoryFactory(seed.fs),
                process: MemoryFactory(seed.process),
            },
        )
        .map_err(BootError::Registration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryAssetFs, MemoryRasterProcess, MemorySeed};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use std::collections::BTreeMap;

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config {
            repo_root: PathBuf::new(),
            default_scale: 4,
        };
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config {
            repo_root: PathBuf::from("/nonexistent/forge-asset-cook-repo"),
            default_scale: 4,
        };
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap();
        let dup = reg
            .register(register(Config::default()).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.asset_cook.conflict", &[SERVICE_BINDING], &[], ())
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

    // Conformance Test 3: downstream consumer requiring asset-cook bindings fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.asset_cook.test_consumer",
                &["forge.asset_cook.test_consumer.out"],
                &[SERVICE_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing asset-cook binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { .. }
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered asset-cook group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let fs = MemoryAssetFs::new();
        fs.seed("/assets/level.json", b"{\"id\":\"lvl-1\"}".to_vec());
        let proc = MemoryRasterProcess::ok("png-ok");

        let frozen = Registry::new()
            .register(register_with(Config::default(), fs, proc).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();

        let fs_prov = Singleton::new(f.fs.create().unwrap());
        let bytes = fs_prov
            .acquire()
            .unwrap()
            .execute(AssetFsRequest::ReadBytes(PathBuf::from(
                "/assets/level.json",
            )))
            .unwrap();
        assert_eq!(
            bytes,
            AssetFsResponse::Bytes(b"{\"id\":\"lvl-1\"}".to_vec())
        );

        let proc_prov = Transient::new(f.process);
        let out = proc_prov
            .acquire()
            .unwrap()
            .execute(RasterProcRequest {
                program: "magick".into(),
                args: vec![],
                env_overrides: BTreeMap::new(),
            })
            .unwrap();
        assert_eq!(out.stdout, "png-ok");

        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
