//! Standard `boot` module for `forge-doc-tools`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, process, and `DocToolsService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

use crate::assembly::{DocToolsConfig, DocToolsFactory, DocToolsService};
use crate::ports::{
    DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse, SystemDocFs,
};
use crate::process::SystemDocProcess;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

pub const GROUP_ID: &str = "forge.doc_tools";
pub const FS_BINDING: &str = "forge.doc_tools.fs";
pub const PROCESS_BINDING: &str = "forge.doc_tools.process";
pub const SERVICE_BINDING: &str = "forge.doc_tools.service";

/// Pure startup configuration for `forge-doc-tools`.
pub type Config = DocToolsConfig;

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
            Self::Configuration(msg) => write!(f, "doc-tools configuration error: {msg}"),
            Self::Registration(err) => write!(f, "doc-tools registration error: {err}"),
            Self::Construction(msg) => write!(f, "doc-tools construction error: {msg}"),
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

/// Repeatable `Factory` for `SystemDocFs`.
///
/// Validates `repo_root` exists as a directory only at `create()`, never at `register()`.
#[derive(Clone, Debug)]
pub struct FsFactory {
    repo_root: PathBuf,
}

impl Factory<SystemDocFs> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemDocFs, Self::Error> {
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
        Ok(SystemDocFs)
    }
}

/// Repeatable `Factory` for `SystemDocProcess`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessFactory;

impl Factory<SystemDocProcess> for ProcessFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemDocProcess, Self::Error> {
        Ok(SystemDocProcess)
    }
}

/// Repeatable `Factory` for `DocToolsService<F, P>` returning `BootError`.
#[derive(Clone, Debug)]
pub struct ServiceFactory<F, P> {
    inner: DocToolsFactory<F, P>,
}

impl<F, P> ServiceFactory<F, P>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError> + Clone,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError> + Clone,
{
    pub fn new(config: Config, fs: F, process: P) -> Self {
        Self {
            inner: DocToolsFactory::new(config, fs, process),
        }
    }
}

impl<F, P> Factory<DocToolsService<F, P>> for ServiceFactory<F, P>
where
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError> + Clone,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError> + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<DocToolsService<F, P>, Self::Error> {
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
    pub service: ServiceFactory<SystemDocFs, SystemDocProcess>,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F, P> {
    pub fs: InjectedFactory<F>,
    pub process: InjectedFactory<P>,
    pub service: ServiceFactory<F, P>,
}

/// Effect-free production registrar for `forge-doc-tools`.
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
            service: ServiceFactory::new(config, SystemDocFs, SystemDocProcess),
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
    F: IoClient<Request = DocFsRequest, Response = DocFsResponse, Error = DocError> + Clone,
    P: IoClient<Request = DocProcRequest, Response = DocProcResponse, Error = DocError> + Clone,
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
    //! In-memory doubles for `forge-doc-tools::boot`.

    use super::{BootError, FS_BINDING, PROCESS_BINDING, SERVICE_BINDING};
    use crate::ports::{DocError, DocFsRequest, DocFsResponse, DocProcRequest, DocProcResponse};
    use forge_core::bootstrap::PreparedGroup;
    use forge_core::io_client::IoClient;
    use forge_core::provider::Factory;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.doc_tools.memory";

    /// In-memory `DocFsRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct MemoryDocFs {
        files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
    }

    impl MemoryDocFs {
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

    impl IoClient for MemoryDocFs {
        type Request = DocFsRequest;
        type Response = DocFsResponse;
        type Error = DocError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                DocFsRequest::ReadBytes(path) => files
                    .get(&path)
                    .cloned()
                    .map(DocFsResponse::Bytes)
                    .ok_or_else(|| DocError::Io(format!("missing {}", path.display()))),
                DocFsRequest::WriteBytes { path, bytes } => {
                    files.insert(path, bytes);
                    Ok(DocFsResponse::Unit)
                }
                DocFsRequest::CopyFile { from, to } => {
                    let bytes = files
                        .get(&from)
                        .cloned()
                        .ok_or_else(|| DocError::Io(format!("missing {}", from.display())))?;
                    files.insert(to, bytes);
                    Ok(DocFsResponse::Unit)
                }
                DocFsRequest::CreateDirAll(_) | DocFsRequest::RemoveDirAll(_) => {
                    Ok(DocFsResponse::Unit)
                }
                DocFsRequest::IsFile(path) => Ok(DocFsResponse::Bool(files.contains_key(&path))),
                DocFsRequest::IsSymlink(_) => Ok(DocFsResponse::Bool(false)),
                DocFsRequest::CreateTempDir { prefix } => {
                    Ok(DocFsResponse::Path(PathBuf::from(format!("/mem/{prefix}"))))
                }
            }
        }
    }

    /// In-memory `DocProcRequest` `IoClient` double.
    #[derive(Clone, Debug)]
    pub struct MemoryDocProcess {
        stdout: String,
        recorded: Arc<Mutex<Vec<DocProcRequest>>>,
    }

    impl MemoryDocProcess {
        pub fn ok(stdout: impl Into<String>) -> Self {
            Self {
                stdout: stdout.into(),
                recorded: Arc::new(Mutex::new(Vec::new())),
            }
        }

        pub fn call_count(&self) -> usize {
            self.recorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .len()
        }
    }

    impl Default for MemoryDocProcess {
        fn default() -> Self {
            Self::ok("")
        }
    }

    impl IoClient for MemoryDocProcess {
        type Request = DocProcRequest;
        type Response = DocProcResponse;
        type Error = DocError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            self.recorded
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(request);
            Ok(DocProcResponse {
                exit_code: 0,
                stdout: self.stdout.clone(),
                stderr: String::new(),
            })
        }
    }

    #[derive(Clone, Default, Debug)]
    pub struct MemorySeed {
        pub fs: MemoryDocFs,
        pub process: MemoryDocProcess,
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
        pub fs: MemoryFactory<MemoryDocFs>,
        pub process: MemoryFactory<MemoryDocProcess>,
    }

    /// Stage in-memory doubles for `forge-doc-tools` (`requires: &[]`).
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
    use crate::boot::memory::{MemoryDocFs, MemoryDocProcess, MemorySeed};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use std::collections::BTreeMap;

    fn sample_config(repo_root: &str) -> Config {
        Config {
            repo_root: PathBuf::from(repo_root),
            mermaid_renderer: crate::EXPECTED_RENDERER.into(),
        }
    }

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config {
            repo_root: PathBuf::new(),
            mermaid_renderer: crate::EXPECTED_RENDERER.into(),
        };
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let group = register(sample_config("/nonexistent/forge-doc-tools-repo"))
            .expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(register(sample_config("/repo")).unwrap())
            .unwrap();
        let dup = reg
            .register(register(sample_config("/repo")).unwrap())
            .expect_err("duplicate group rejected");
        assert_eq!(
            dup.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup.original().group_count(), 1);

        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.doc_tools.conflict", &[SERVICE_BINDING], &[], ())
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

    // Conformance Test 3: downstream consumer requiring doc-tools bindings fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.doc_tools.test_consumer",
                &["forge.doc_tools.test_consumer.out"],
                &[SERVICE_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing doc-tools binding fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { .. }
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(register(sample_config("/repo")).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered doc-tools group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let fs = MemoryDocFs::new();
        fs.seed("/repo/doc.mmd", b"graph TD\nA-->B\n".to_vec());
        let proc = MemoryDocProcess::ok("rendered");

        let frozen = Registry::new()
            .register(register_with(sample_config("/repo"), fs, proc).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();

        let fs_prov = Singleton::new(f.fs.create().unwrap());
        let bytes = fs_prov
            .acquire()
            .unwrap()
            .execute(DocFsRequest::ReadBytes(PathBuf::from("/repo/doc.mmd")))
            .unwrap();
        assert_eq!(bytes, DocFsResponse::Bytes(b"graph TD\nA-->B\n".to_vec()));

        let proc_prov = Transient::new(f.process);
        let out = proc_prov
            .acquire()
            .unwrap()
            .execute(DocProcRequest {
                program: "mmdc".into(),
                args: vec!["--version".into()],
                env_overrides: BTreeMap::new(),
            })
            .unwrap();
        assert_eq!(out.stdout, "rendered");

        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
