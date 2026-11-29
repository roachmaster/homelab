//! Standard `boot` module for `forge-repo-tools`.
//!
//! Normalizes `assembly.rs` into the workspace boot convention: fixed
//! `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed `BootError`,
//! repeatable `Factory` impls for FS, process, QA driver, and `RepoToolsService`,
//! effect-free `register` / `register_with`, and `boot::memory` doubles.

use crate::assembly::{RepoToolsConfig, RepoToolsFactory, RepoToolsService};
use crate::error::RepoToolError;
use crate::ports::{
    QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse, SystemRepoFs,
};
use crate::process::SystemRepoProcess;
use crate::qa_driver::SystemQaDriver;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

pub const GROUP_ID: &str = "forge.repo_tools";
pub const FS_BINDING: &str = "forge.repo_tools.fs";
pub const PROCESS_BINDING: &str = "forge.repo_tools.process";
pub const QA_DRIVER_BINDING: &str = "forge.repo_tools.qa_driver";
pub const SERVICE_BINDING: &str = "forge.repo_tools.service";

/// Pure startup configuration for `forge-repo-tools`.
pub type Config = RepoToolsConfig;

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
            Self::Configuration(msg) => write!(f, "repo-tools configuration error: {msg}"),
            Self::Registration(err) => write!(f, "repo-tools registration error: {err}"),
            Self::Construction(msg) => write!(f, "repo-tools construction error: {msg}"),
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

/// Repeatable `Factory` for `SystemRepoFs`.
///
/// Validates `repo_root` exists as a directory only at `create()`, never at `register()`.
#[derive(Clone, Debug)]
pub struct FsFactory {
    repo_root: PathBuf,
}

impl Factory<SystemRepoFs> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemRepoFs, Self::Error> {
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
        Ok(SystemRepoFs)
    }
}

/// Repeatable `Factory` for `SystemRepoProcess`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessFactory;

impl Factory<SystemRepoProcess> for ProcessFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemRepoProcess, Self::Error> {
        Ok(SystemRepoProcess)
    }
}

/// Repeatable `Factory` for `SystemQaDriver`.
#[derive(Clone, Copy, Debug, Default)]
pub struct QaDriverFactory;

impl Factory<SystemQaDriver> for QaDriverFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemQaDriver, Self::Error> {
        Ok(SystemQaDriver)
    }
}

/// Repeatable `Factory` for `RepoToolsService<F, P>` returning `BootError`.
#[derive(Clone, Debug)]
pub struct ServiceFactory<F, P> {
    inner: RepoToolsFactory<F, P>,
}

impl<F, P> ServiceFactory<F, P>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
{
    pub fn new(config: Config, fs: F, proc: P) -> Self {
        Self {
            inner: RepoToolsFactory::new(config, fs, proc),
        }
    }
}

impl<F, P> Factory<RepoToolsService<F, P>> for ServiceFactory<F, P>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<RepoToolsService<F, P>, Self::Error> {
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
    pub qa_driver: QaDriverFactory,
    pub service: ServiceFactory<SystemRepoFs, SystemRepoProcess>,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<F, P, Q> {
    pub fs: InjectedFactory<F>,
    pub process: InjectedFactory<P>,
    pub qa_driver: InjectedFactory<Q>,
    pub service: ServiceFactory<F, P>,
}

/// Effect-free production registrar for `forge-repo-tools`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    let repo_root = config.repo_root.clone();
    PreparedGroup::new(
        GROUP_ID,
        &[
            FS_BINDING,
            PROCESS_BINDING,
            QA_DRIVER_BINDING,
            SERVICE_BINDING,
        ],
        &[],
        Factories {
            fs: FsFactory { repo_root },
            process: ProcessFactory,
            qa_driver: QaDriverFactory,
            service: ServiceFactory::new(config, SystemRepoFs, SystemRepoProcess),
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected FS, process, and QA driver doubles.
pub fn register_with<F, P, Q>(
    config: Config,
    fs: F,
    proc: P,
    qa_driver: Q,
) -> Result<PreparedGroup<GenericFactories<F, P, Q>>, BootError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError> + Clone,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>
        + Clone,
    Q: IoClient<Request = QaDriverRequest, Response = QaDriverOutcome, Error = RepoToolError>
        + Clone,
{
    config
        .validate()
        .map_err(|err| BootError::Configuration(err.to_string()))?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            FS_BINDING,
            PROCESS_BINDING,
            QA_DRIVER_BINDING,
            SERVICE_BINDING,
        ],
        &[],
        GenericFactories {
            fs: InjectedFactory { value: fs.clone() },
            process: InjectedFactory {
                value: proc.clone(),
            },
            qa_driver: InjectedFactory { value: qa_driver },
            service: ServiceFactory::new(config, fs, proc),
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    //! In-memory doubles for `forge-repo-tools::boot`.

    use super::{BootError, FS_BINDING, PROCESS_BINDING, QA_DRIVER_BINDING, SERVICE_BINDING};
    use crate::error::RepoToolError;
    use crate::ports::{
        QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
        RepoProcResponse,
    };
    use forge_core::bootstrap::PreparedGroup;
    use forge_core::io_client::IoClient;
    use forge_core::provider::Factory;
    use std::collections::{BTreeMap, VecDeque};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.repo_tools.memory";

    /// In-memory `RepoFsRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct MemoryRepoFs {
        files: Arc<Mutex<BTreeMap<PathBuf, Vec<u8>>>>,
        calls: Arc<Mutex<Vec<RepoFsRequest>>>,
    }

    impl MemoryRepoFs {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn seed(&self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) {
            self.files
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(path.into(), bytes.into());
        }

        pub fn call_count(&self) -> usize {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).len()
        }

        pub fn recorded_requests(&self) -> Vec<RepoFsRequest> {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
        }
    }

    impl IoClient for MemoryRepoFs {
        type Request = RepoFsRequest;
        type Response = RepoFsResponse;
        type Error = RepoToolError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            self.calls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(request.clone());
            let mut files = self.files.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                RepoFsRequest::ReadBytes(p) => files
                    .get(&p)
                    .cloned()
                    .map(RepoFsResponse::Bytes)
                    .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display()))),
                RepoFsRequest::WriteBytes { path, bytes } => {
                    files.insert(path, bytes);
                    Ok(RepoFsResponse::Unit)
                }
                RepoFsRequest::IsFile(p) => Ok(RepoFsResponse::Bool(files.contains_key(&p))),
                RepoFsRequest::IsDir(dir) => {
                    let has = files.keys().any(|p| p.starts_with(&dir));
                    Ok(RepoFsResponse::Bool(has))
                }
                RepoFsRequest::IsSymlink(_) => Ok(RepoFsResponse::Bool(false)),
                RepoFsRequest::ReadLink(p) => Ok(RepoFsResponse::Path(p)),
                RepoFsRequest::FileLen(p) => files
                    .get(&p)
                    .map(|b| RepoFsResponse::Len(b.len() as u64))
                    .ok_or_else(|| RepoToolError::Io(format!("missing {}", p.display()))),
                RepoFsRequest::ListDir(dir) => {
                    let mut entries: Vec<String> = files
                        .keys()
                        .filter_map(|p| {
                            if p.parent() == Some(dir.as_path()) {
                                p.file_name().and_then(|n| n.to_str()).map(str::to_string)
                            } else {
                                None
                            }
                        })
                        .collect();
                    entries.sort();
                    entries.dedup();
                    Ok(RepoFsResponse::Entries(entries))
                }
                RepoFsRequest::WalkFiles { root, .. } => {
                    let mut paths: Vec<PathBuf> = files
                        .keys()
                        .filter(|p| p.starts_with(&root))
                        .cloned()
                        .collect();
                    paths.sort();
                    Ok(RepoFsResponse::Paths(paths))
                }
                RepoFsRequest::CreateTempDir { parent, prefix } => {
                    Ok(RepoFsResponse::Path(parent.join(prefix)))
                }
                RepoFsRequest::CopyTreeFollowRoot { .. } => Ok(RepoFsResponse::Unit),
                RepoFsRequest::FindExecutable(name) => {
                    Ok(RepoFsResponse::OptPath(Some(PathBuf::from(name))))
                }
            }
        }
    }

    /// In-memory `RepoProcRequest` `IoClient` double with optional FIFO scripted
    /// responses and call recording.
    #[derive(Clone, Debug)]
    pub struct MemoryRepoProcess {
        stdout: Vec<u8>,
        scripted: Arc<Mutex<VecDeque<Result<RepoProcResponse, RepoToolError>>>>,
        calls: Arc<Mutex<Vec<RepoProcRequest>>>,
    }

    impl MemoryRepoProcess {
        pub fn ok(stdout: &[u8]) -> Self {
            Self {
                stdout: stdout.to_vec(),
                scripted: Arc::new(Mutex::new(VecDeque::new())),
                calls: Arc::new(Mutex::new(Vec::new())),
            }
        }

        pub fn push_response(&self, exit_code: i32, stdout: &[u8], stderr: &[u8]) {
            self.scripted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push_back(Ok(RepoProcResponse {
                    exit_code,
                    stdout: stdout.to_vec(),
                    stderr: stderr.to_vec(),
                }));
        }

        pub fn push_error(&self, err: RepoToolError) {
            self.scripted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push_back(Err(err));
        }

        pub fn call_count(&self) -> usize {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).len()
        }

        pub fn recorded_requests(&self) -> Vec<RepoProcRequest> {
            self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
        }
    }

    impl Default for MemoryRepoProcess {
        fn default() -> Self {
            Self::ok(b"")
        }
    }

    impl IoClient for MemoryRepoProcess {
        type Request = RepoProcRequest;
        type Response = RepoProcResponse;
        type Error = RepoToolError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            self.calls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(request);
            if let Some(next) = self
                .scripted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .pop_front()
            {
                return next;
            }
            Ok(RepoProcResponse {
                exit_code: 0,
                stdout: self.stdout.clone(),
                stderr: Vec::new(),
            })
        }
    }

    /// In-memory `QaDriverRequest` `IoClient` double.
    #[derive(Clone, Copy, Debug)]
    pub struct MemoryQaDriver {
        outcome: QaDriverOutcome,
    }

    impl MemoryQaDriver {
        pub fn returning(outcome: QaDriverOutcome) -> Self {
            Self { outcome }
        }
    }

    impl Default for MemoryQaDriver {
        fn default() -> Self {
            Self::returning(QaDriverOutcome::Passed)
        }
    }

    impl IoClient for MemoryQaDriver {
        type Request = QaDriverRequest;
        type Response = QaDriverOutcome;
        type Error = RepoToolError;

        fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
            Ok(self.outcome)
        }
    }

    #[derive(Clone, Default, Debug)]
    pub struct MemorySeed {
        pub fs: MemoryRepoFs,
        pub process: MemoryRepoProcess,
        pub qa_driver: MemoryQaDriver,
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
        pub fs: MemoryFactory<MemoryRepoFs>,
        pub process: MemoryFactory<MemoryRepoProcess>,
        pub qa_driver: MemoryFactory<MemoryQaDriver>,
    }

    /// Stage in-memory doubles for `forge-repo-tools` (`requires: &[]`).
    pub fn register(seed: MemorySeed) -> Result<PreparedGroup<MemoryFactories>, BootError> {
        PreparedGroup::new(
            MEMORY_GROUP_ID,
            &[
                FS_BINDING,
                PROCESS_BINDING,
                QA_DRIVER_BINDING,
                SERVICE_BINDING,
            ],
            &[],
            MemoryFactories {
                fs: MemoryFactory(seed.fs),
                process: MemoryFactory(seed.process),
                qa_driver: MemoryFactory(seed.qa_driver),
            },
        )
        .map_err(BootError::Registration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryQaDriver, MemoryRepoFs, MemoryRepoProcess, MemorySeed};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use std::collections::BTreeMap;

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config {
            repo_root: PathBuf::new(),
            rust_root: PathBuf::new(),
        };
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config::for_repo_root("/nonexistent/forge-repo-tools-root");
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let cfg = Config::for_repo_root("/repo");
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
                PreparedGroup::new("forge.repo_tools.conflict", &[SERVICE_BINDING], &[], ())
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

    // Conformance Test 3: downstream consumer requiring repo-tools bindings fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.repo_tools.test_consumer",
                &["forge.repo_tools.test_consumer.out"],
                &[SERVICE_BINDING, QA_DRIVER_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing repo-tools bindings fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { .. }
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(register(Config::for_repo_root("/repo")).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered repo-tools group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let fs = MemoryRepoFs::new();
        fs.seed("/repo/Cargo.toml", b"[workspace]\n".to_vec());
        let proc = MemoryRepoProcess::ok(b"ok\n");
        let qa = MemoryQaDriver::returning(QaDriverOutcome::Passed);

        let frozen = Registry::new()
            .register(register_with(Config::for_repo_root("/repo"), fs, proc, qa).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();

        let fs_prov = Singleton::new(f.fs.create().unwrap());
        let out = fs_prov
            .acquire()
            .unwrap()
            .execute(RepoFsRequest::ReadBytes(PathBuf::from("/repo/Cargo.toml")))
            .unwrap();
        assert_eq!(out, RepoFsResponse::Bytes(b"[workspace]\n".to_vec()));

        let qa_prov = Transient::new(f.qa_driver);
        let outcome = qa_prov
            .acquire()
            .unwrap()
            .execute(QaDriverRequest {
                script: PathBuf::from("/repo/qa.mjs"),
                assets: PathBuf::from("/repo/assets"),
                agent: PathBuf::from("/repo/agent"),
                fixture: PathBuf::from("/repo/fixture"),
                browser_output: PathBuf::from("/tmp/out"),
                env_overrides: BTreeMap::new(),
                timeout_secs: 30,
            })
            .unwrap();
        assert_eq!(outcome, QaDriverOutcome::Passed);

        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
