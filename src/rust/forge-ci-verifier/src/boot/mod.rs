//! Standard `boot` module for `forge-ci-verifier`.
//!
//! Exports `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` ports for process execution (`NativeProcess`),
//! stage emission, and verifier filesystem operations, effect-free `register`
//! and `register_with`, and `boot::memory` doubles.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::{
    Config as VerifierConfig, ExecutionRequest, ExecutionResult, NativeProcess, VerificationHost,
};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::PathBuf;

pub const GROUP_ID: &str = "forge.ci_verifier";
pub const PROCESS_BINDING: &str = "forge.ci_verifier.process";
pub const STAGE_BINDING: &str = "forge.ci_verifier.stage";
pub const FS_BINDING: &str = "forge.ci_verifier.fs";
pub const HOST_BINDING: &str = "forge.ci_verifier.host";

/// Prepared filesystem request covering artifacts, cargo cache/session, source, and supervision files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifierFsRequest {
    ReadBytes(PathBuf),
    WriteBytes { path: PathBuf, bytes: Vec<u8> },
    Exists(PathBuf),
}

/// Typed outcome from a `VerifierFsRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifierFsResponse {
    Bytes(Vec<u8>),
    Written,
    Exists(bool),
}

/// Production filesystem `IoClient` for `forge-ci-verifier`.
#[derive(Clone, Debug)]
pub struct SystemVerifierFs {
    work_root: PathBuf,
}

impl SystemVerifierFs {
    pub fn new(work_root: PathBuf) -> Self {
        Self { work_root }
    }

    pub fn work_root(&self) -> &std::path::Path {
        &self.work_root
    }
}

impl IoClient for SystemVerifierFs {
    type Request = VerifierFsRequest;
    type Response = VerifierFsResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            VerifierFsRequest::ReadBytes(path) => std::fs::read(&path)
                .map(VerifierFsResponse::Bytes)
                .map_err(|err| BootError::Construction(format!("read {}: {err}", path.display()))),
            VerifierFsRequest::WriteBytes { path, bytes } => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|err| {
                        BootError::Construction(format!("mkdir {}: {err}", parent.display()))
                    })?;
                }
                std::fs::write(&path, bytes)
                    .map(|()| VerifierFsResponse::Written)
                    .map_err(|err| {
                        BootError::Construction(format!("write {}: {err}", path.display()))
                    })
            }
            VerifierFsRequest::Exists(path) => Ok(VerifierFsResponse::Exists(path.exists())),
        }
    }
}

/// Prepared stage-event emission request for `stage.rs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageEmitRequest {
    pub stage_id: String,
    pub status: String,
    pub detail: String,
}

/// Typed stage-event emission response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageEmitResponse {
    pub accepted: bool,
}

/// Production stage emitter `IoClient` handle.
#[derive(Clone, Debug)]
pub struct SystemStageEmitter {
    jenkins_instance: String,
}

impl SystemStageEmitter {
    pub fn jenkins_instance(&self) -> &str {
        &self.jenkins_instance
    }
}

impl IoClient for SystemStageEmitter {
    type Request = StageEmitRequest;
    type Response = StageEmitResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        if request.stage_id.trim().is_empty() {
            return Err(BootError::Configuration(
                "stage_id must not be empty".into(),
            ));
        }
        Ok(StageEmitResponse { accepted: true })
    }
}

/// Pure startup configuration for `forge-ci-verifier`.
#[derive(Clone, Debug)]
pub struct Config {
    pub verifier: VerifierConfig,
}

impl Config {
    pub fn new(verifier: VerifierConfig) -> Self {
        Self { verifier }
    }

    /// Pure configuration validation without touching disk or spawning processes.
    pub fn validate(&self) -> Result<(), BootError> {
        self.verifier.validate().map_err(BootError::Configuration)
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
            Self::Configuration(msg) => write!(f, "ci-verifier configuration error: {msg}"),
            Self::Registration(err) => write!(f, "ci-verifier registration error: {err}"),
            Self::Construction(msg) => write!(f, "ci-verifier construction error: {msg}"),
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

/// Repeatable `Factory` for `NativeProcess`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProcessFactory;

impl Factory<NativeProcess> for ProcessFactory {
    type Error = BootError;

    fn create(&self) -> Result<NativeProcess, Self::Error> {
        Ok(NativeProcess)
    }
}

/// Repeatable `Factory` for `SystemStageEmitter`.
#[derive(Clone, Debug)]
pub struct StageFactory {
    jenkins_instance: String,
}

impl Factory<SystemStageEmitter> for StageFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemStageEmitter, Self::Error> {
        Ok(SystemStageEmitter {
            jenkins_instance: self.jenkins_instance.clone(),
        })
    }
}

/// Repeatable `Factory` for `SystemVerifierFs`.
///
/// Validates `work_root` exists as a non-symlink directory only at `create()`.
#[derive(Clone, Debug)]
pub struct FsFactory {
    work_root: PathBuf,
}

impl Factory<SystemVerifierFs> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemVerifierFs, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.work_root).map_err(|err| {
            BootError::Construction(format!(
                "work_root {} unavailable: {err}",
                self.work_root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "work_root {} must be a real directory",
                self.work_root.display()
            )));
        }
        Ok(SystemVerifierFs::new(self.work_root.clone()))
    }
}

/// 2-stage recipe for `VerificationHost<P>`; binds any process `IoClient` post-freeze.
#[derive(Clone, Debug)]
pub struct HostRecipe {
    config: VerifierConfig,
}

impl HostRecipe {
    pub fn bind<P>(self, process: P) -> HostFactory<P>
    where
        P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String> + Clone,
    {
        HostFactory {
            config: self.config,
            process,
        }
    }
}

/// Repeatable `Factory` producing `VerificationHost<P>`.
#[derive(Clone, Debug)]
pub struct HostFactory<P = NativeProcess> {
    config: VerifierConfig,
    process: P,
}

impl<P> Factory<VerificationHost<P>> for HostFactory<P>
where
    P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String> + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<VerificationHost<P>, Self::Error> {
        Ok(VerificationHost::new(
            self.config.clone(),
            self.process.clone(),
        ))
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
    pub process: ProcessFactory,
    pub stage: StageFactory,
    pub fs: FsFactory,
    pub host: HostRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>`.
#[derive(Clone, Debug)]
pub struct GenericFactories<P, S, F> {
    pub process: InjectedFactory<P>,
    pub stage: InjectedFactory<S>,
    pub fs: InjectedFactory<F>,
    pub host: HostFactory<P>,
}

/// Effect-free production registrar for `forge-ci-verifier`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    let jenkins_instance = config.verifier.jenkins_instance.clone();
    let work_root = config.verifier.work_root.clone();
    PreparedGroup::new(
        GROUP_ID,
        &[PROCESS_BINDING, STAGE_BINDING, FS_BINDING, HOST_BINDING],
        &[],
        Factories {
            process: ProcessFactory,
            stage: StageFactory { jenkins_instance },
            fs: FsFactory { work_root },
            host: HostRecipe {
                config: config.verifier,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected process, stage, and FS doubles.
pub fn register_with<P, S, F>(
    config: Config,
    process: P,
    stage: S,
    fs: F,
) -> Result<PreparedGroup<GenericFactories<P, S, F>>, BootError>
where
    P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String> + Clone,
    S: IoClient<Request = StageEmitRequest, Response = StageEmitResponse, Error = BootError>
        + Clone,
    F: IoClient<Request = VerifierFsRequest, Response = VerifierFsResponse, Error = BootError>
        + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[PROCESS_BINDING, STAGE_BINDING, FS_BINDING, HOST_BINDING],
        &[],
        GenericFactories {
            process: InjectedFactory {
                value: process.clone(),
            },
            stage: InjectedFactory { value: stage },
            fs: InjectedFactory { value: fs },
            host: HostFactory {
                config: config.verifier,
                process,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemoryProcess, MemorySeed, MemoryStageEmitter, MemoryVerifierFs};
    use crate::ProcessAuthority;
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use std::collections::BTreeMap;
    use std::sync::{atomic::AtomicBool, Arc};
    use std::time::{Duration, Instant};

    fn sample_config(work_root: PathBuf) -> Config {
        let digest = "a".repeat(64);
        Config::new(VerifierConfig {
            jenkins_instance: "ci-primary".into(),
            version: 1,
            result_version: 4,
            child_sha256: digest.clone(),
            verification_profile: forge_jenkins::native_policy::NATIVE_PROFILE.into(),
            verifier_sha256: digest.clone(),
            policy_sha256: digest.clone(),
            policy_path: PathBuf::from(format!(
                "/opt/forge-ci/native-verifier-{}/policy.json",
                &digest[..16]
            )),
            projects: vec!["homelab".into()],
            build_user: "forge_ci".into(),
            submitter_user: "jenkins".into(),
            spool_root: PathBuf::from("/var/spool/forge-ci"),
            results_root: PathBuf::from("/var/lib/forge-ci/results"),
            work_root,
            toolchain: PathBuf::from("/opt/rust"),
            cargo_registry: PathBuf::from("/var/cache/cargo"),
            node_modules: PathBuf::from("/opt/node_modules"),
            timeout_seconds: 600,
            require_main_ancestor: true,
            portal_artifact_export: false,
            cargo_cache: None,
        })
    }

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let mut bad = sample_config(PathBuf::from("/var/lib/forge-ci/work"));
        bad.verifier.timeout_seconds = 0;
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = sample_config(PathBuf::from("/nonexistent/forge-ci-verifier-work"));
        let group = register(cfg).expect("register succeeds without touching disk");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let cfg = sample_config(PathBuf::from("/var/lib/forge-ci/work"));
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
                PreparedGroup::new("forge.ci_verifier.conflict", &[PROCESS_BINDING], &[], ())
                    .unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: PROCESS_BINDING.into(),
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

    // Conformance Test 3: downstream consumer requiring verifier bindings fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.ci_verifier.test_consumer",
                &["forge.ci_verifier.test_consumer.out"],
                &[PROCESS_BINDING, HOST_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing verifier bindings fails freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { .. }
        ));

        let misordered = Registry::new()
            .register(consumer())
            .unwrap()
            .register(register(sample_config(PathBuf::from("/var/lib/forge-ci/work"))).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered verifier group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let process = MemoryProcess::ok(0, b"verified");
        let stage = MemoryStageEmitter::new();
        let fs = MemoryVerifierFs::new();

        let cfg = sample_config(PathBuf::from("/var/lib/forge-ci/work"));
        let frozen = Registry::new()
            .register(register_with(cfg, process, stage, fs).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();

        let proc_prov = Singleton::new(f.process.create().unwrap());
        let res = proc_prov
            .acquire()
            .unwrap()
            .execute(ExecutionRequest {
                argv: vec!["/bin/true".into()],
                cwd: None,
                env: BTreeMap::new(),
                deadline: Instant::now() + Duration::from_secs(5),
                max_output: 1024,
                cancellation: Arc::new(AtomicBool::new(false)),
                cancellation_file: None,
                log: None,
                authority: ProcessAuthority::TrustedObservation,
            })
            .unwrap();
        assert_eq!(res.code, 0);
        assert_eq!(res.stdout, b"verified");

        let stage_prov = Transient::new(f.stage);
        let stage_res = stage_prov
            .acquire()
            .unwrap()
            .execute(StageEmitRequest {
                stage_id: "check".into(),
                status: "passed".into(),
                detail: "ok".into(),
            })
            .unwrap();
        assert!(stage_res.accepted);

        let fs_prov = Singleton::new(f.fs.create().unwrap());
        let path = PathBuf::from("/var/lib/forge-ci/work/receipt.json");
        fs_prov
            .acquire()
            .unwrap()
            .execute(VerifierFsRequest::WriteBytes {
                path: path.clone(),
                bytes: b"{}".to_vec(),
            })
            .unwrap();
        assert_eq!(
            fs_prov
                .acquire()
                .unwrap()
                .execute(VerifierFsRequest::Exists(path))
                .unwrap(),
            VerifierFsResponse::Exists(true)
        );
        let _host = f.host.create().unwrap();

        let mem_frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem_frozen.group_count(), 1);
    }
}
