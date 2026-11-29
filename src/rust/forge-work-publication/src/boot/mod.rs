//! Standard `boot` module for `forge-work-publication`.
//!
//! Serves as the workspace template for Forge capability bootstrap:
//! - Fixed `GROUP_ID` and `*_BINDING` constants
//! - Pure `Config` with side-effect-free `Config::validate()`
//! - Typed `BootError` preserving configuration, registration, and construction failures
//! - 2-stage `Recipe::bind(...)` -> `Factory<T>` wiring for upstream `IoClient` and store ports
//! - Cohesive `Factories` and `GenericFactories` bundles where every factory implements `Factory<T>`
//! - Effect-free `register(config)` and `register_with(...)` returning `PreparedGroup`
//! - In-memory doubles under `boot::memory` (`#[cfg(any(test, feature = "test-doubles"))]`)

pub mod fs;
#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

use crate::artifact_source::SourceLimits;
use crate::delivery_stores::{DeliveryStorePort, DeliveryVerificationStore, MergeStorePort};
use crate::identity_store::MAX_SNAPSHOT_BYTES;
use crate::jenkins_observer::IoClientObserverExecute;
use crate::publication_clients::{CommandExecutor, PublicationError, PublicationResult};
use crate::verifier_parity::RustAstPort;
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_work_worker::boot::PROCESS_EXEC_BINDING;
use forge_work_worker::process_exec::{ProcessOutput, ProcessRequest};
use forge_work_worker::WorkerError;
use std::error::Error;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub use fs::{
    PublicationFsError, PublicationFsRequest, PublicationFsResponse, SystemPublicationFs,
};

pub const GROUP_ID: &str = "forge.work_publication";
pub const OBSERVER_EXEC_BINDING: &str = "forge.work_publication.observer_exec";
pub const AST_PORT_BINDING: &str = "forge.work_publication.ast_port";
pub const FS_BINDING: &str = "forge.work_publication.fs";
pub const DELIVERY_BINDING: &str = "forge.work_publication.delivery";
pub const MERGE_BINDING: &str = "forge.work_publication.merge";

/// Upstream store binding owned by `forge-work-publication` and provided by
/// `forge-postgres` (or `boot::memory` in tests).
pub const STORE_BINDING: &str = "forge.work_publication.store";

/// Upstream Jenkins client binding required by publication delivery/observer wiring.
pub const JENKINS_CLIENT_BINDING: &str = forge_jenkins::boot::CLIENT_BINDING;

/// Pure startup configuration for `forge-work-publication`.
///
/// No environment variables, filesystem checks, or network calls occur here.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub state_root: PathBuf,
    pub owner_uid: Option<u32>,
    pub max_snapshot_bytes: usize,
    pub observer_timeout_secs: u64,
    pub source_limits: SourceLimits,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            state_root: PathBuf::from("/var/lib/forge/publication"),
            owner_uid: None,
            max_snapshot_bytes: MAX_SNAPSHOT_BYTES,
            observer_timeout_secs: 30,
            source_limits: SourceLimits::default(),
        }
    }
}

impl Config {
    pub fn new(state_root: impl Into<PathBuf>) -> Self {
        Self {
            state_root: state_root.into(),
            ..Self::default()
        }
    }

    /// Validate startup configuration purely (no filesystem, env, or network I/O).
    pub fn validate(&self) -> Result<(), BootError> {
        if !self.state_root.is_absolute()
            || self.state_root.as_os_str().is_empty()
            || self
                .state_root
                .components()
                .any(|c| c == Component::ParentDir)
        {
            return Err(BootError::Configuration(
                "state_root must be an absolute path without parent segments".into(),
            ));
        }
        if !(1..=MAX_SNAPSHOT_BYTES).contains(&self.max_snapshot_bytes) {
            return Err(BootError::Configuration(format!(
                "max_snapshot_bytes must be within 1..={MAX_SNAPSHOT_BYTES}"
            )));
        }
        if !(1..=600).contains(&self.observer_timeout_secs) {
            return Err(BootError::Configuration(
                "observer_timeout_secs must be within 1..=600".into(),
            ));
        }
        SourceLimits::new(
            self.source_limits.max_files,
            self.source_limits.max_file_bytes,
            self.source_limits.max_total_bytes,
            self.source_limits.timeout_seconds,
        )
        .map_err(BootError::Configuration)?;
        Ok(())
    }
}

/// Typed startup failure preserving configuration, registration, and post-freeze
/// construction causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BootError {
    Configuration(String),
    Registration(RegistrationError),
    Construction(String),
}

impl fmt::Display for BootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(msg) => write!(f, "publication configuration error: {msg}"),
            Self::Registration(err) => write!(f, "publication registration error: {err}"),
            Self::Construction(msg) => write!(f, "publication construction error: {msg}"),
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

/// Adapts any bounded `ProcessRequest` `IoClient` to `CommandExecutor` for
/// callers and tests that do not require process-group streaming supervision.
#[derive(Clone, Debug)]
pub struct IoClientCommandExecutor<C> {
    client: C,
}

impl<C> IoClientCommandExecutor<C> {
    pub fn new(client: C) -> Self {
        Self { client }
    }
}

impl<C> CommandExecutor for IoClientCommandExecutor<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError> + Send,
{
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        _cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        if argv.is_empty() {
            return Err(PublicationError::new("publication_command_unavailable"));
        }
        let env_pairs: Vec<(&str, &str)> =
            env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let timeout = timeout_seconds.max(1.0).ceil() as u64;
        let mut request = ProcessRequest::cleared(argv.to_vec(), timeout, &[], &env_pairs);
        if let Some(stdin) = data {
            request = request.with_stdin(stdin.to_vec());
        }
        let output = self
            .client
            .execute(request)
            .map_err(|_| PublicationError::new("publication_command_unavailable"))?;
        if output.exit_code == 0 {
            Ok(output.stdout)
        } else {
            Err(PublicationError::new("publication_command_failed"))
        }
    }
}

/// 2-stage recipe for the observer executor. Bound after `Registry::freeze()`
/// to the frozen upstream `process_exec` `IoClient`.
#[derive(Clone, Debug)]
pub struct ObserverExecRecipe {
    timeout_secs: u64,
}

impl ObserverExecRecipe {
    pub fn timeout_secs(&self) -> u64 {
        self.timeout_secs
    }

    pub fn bind<C>(self, client: C) -> ObserverExecFactory<C>
    where
        C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError>
            + Clone
            + Send
            + Sync,
    {
        ObserverExecFactory {
            client,
            timeout_secs: self.timeout_secs,
        }
    }
}

/// Repeatable `Factory` for `IoClientObserverExecute<C>`.
#[derive(Clone, Debug)]
pub struct ObserverExecFactory<C> {
    client: C,
    timeout_secs: u64,
}

impl<C> ObserverExecFactory<C> {
    pub fn timeout_secs(&self) -> u64 {
        self.timeout_secs
    }
}

impl<C> Factory<IoClientObserverExecute<C>> for ObserverExecFactory<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError>
        + Clone
        + Send
        + Sync,
{
    type Error = BootError;

    fn create(&self) -> Result<IoClientObserverExecute<C>, Self::Error> {
        Ok(IoClientObserverExecute::new(self.client.clone()))
    }
}

/// Repeatable `Factory` for the native historical verifier parser port.
#[derive(Clone, Copy, Debug, Default)]
pub struct AstPortFactory;

impl Factory<RustAstPort> for AstPortFactory {
    type Error = BootError;

    fn create(&self) -> Result<RustAstPort, Self::Error> {
        Ok(RustAstPort)
    }
}

/// Repeatable `Factory` for `SystemPublicationFs`.
///
/// Validates at `create()` time (never at `register()` time) that `state_root`
/// exists as a non-symlink directory.
#[derive(Clone, Debug)]
pub struct FsFactory {
    state_root: PathBuf,
    max_snapshot_bytes: usize,
}

impl Factory<SystemPublicationFs> for FsFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemPublicationFs, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.state_root).map_err(|err| {
            BootError::Construction(format!(
                "publication state_root {} unavailable: {err}",
                self.state_root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "publication state_root {} must be a real directory",
                self.state_root.display()
            )));
        }
        Ok(SystemPublicationFs::new(
            self.state_root.clone(),
            self.max_snapshot_bytes,
        ))
    }
}

/// Generic `Factory` returning clones of a caller-injected `IoClient` double.
#[derive(Clone, Debug)]
pub struct InjectedClientFactory<T> {
    client: T,
}

impl<T: Clone> Factory<T> for InjectedClientFactory<T> {
    type Error = BootError;

    fn create(&self) -> Result<T, Self::Error> {
        Ok(self.client.clone())
    }
}

/// Bound delivery runtime handle uniting the delivery store and filesystem `IoClient`.
#[derive(Clone)]
pub struct DeliveryHandle<F> {
    pub state_root: PathBuf,
    pub source_limits: SourceLimits,
    pub store: Arc<dyn DeliveryStorePort>,
    pub fs: F,
}

impl<F> DeliveryHandle<F> {
    pub fn verification_store(&self) -> DeliveryVerificationStore {
        DeliveryVerificationStore {
            store: Arc::clone(&self.store),
        }
    }
}

/// 2-stage recipe for delivery wiring; bound post-freeze to the upstream store and FS `IoClient`.
#[derive(Clone, Debug)]
pub struct DeliveryRecipe {
    state_root: PathBuf,
    source_limits: SourceLimits,
}

impl DeliveryRecipe {
    pub fn bind<F>(self, store: Arc<dyn DeliveryStorePort>, fs: F) -> DeliveryFactory<F>
    where
        F: IoClient<
                Request = PublicationFsRequest,
                Response = PublicationFsResponse,
                Error = PublicationFsError,
            > + Clone,
    {
        DeliveryFactory {
            state_root: self.state_root,
            source_limits: self.source_limits,
            store,
            fs,
        }
    }
}

/// Repeatable `Factory` producing `DeliveryHandle<F>`.
#[derive(Clone)]
pub struct DeliveryFactory<F> {
    state_root: PathBuf,
    source_limits: SourceLimits,
    store: Arc<dyn DeliveryStorePort>,
    fs: F,
}

impl<F> Factory<DeliveryHandle<F>> for DeliveryFactory<F>
where
    F: IoClient<
            Request = PublicationFsRequest,
            Response = PublicationFsResponse,
            Error = PublicationFsError,
        > + Clone,
{
    type Error = BootError;

    fn create(&self) -> Result<DeliveryHandle<F>, Self::Error> {
        Ok(DeliveryHandle {
            state_root: self.state_root.clone(),
            source_limits: self.source_limits,
            store: Arc::clone(&self.store),
            fs: self.fs.clone(),
        })
    }
}

/// Bound merge runtime handle uniting the merge store and bounded process `IoClient`.
#[derive(Clone)]
pub struct MergeHandle<C> {
    pub state_root: PathBuf,
    pub store: Arc<dyn MergeStorePort>,
    pub process_exec: C,
}

impl<C> MergeHandle<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError>
        + Clone
        + Send,
{
    pub fn command_executor(&self) -> IoClientCommandExecutor<C> {
        IoClientCommandExecutor::new(self.process_exec.clone())
    }
}

/// 2-stage recipe for merge wiring; bound post-freeze to the upstream merge store and process `IoClient`.
#[derive(Clone, Debug)]
pub struct MergeRecipe {
    state_root: PathBuf,
}

impl MergeRecipe {
    pub fn bind<C>(self, store: Arc<dyn MergeStorePort>, process_exec: C) -> MergeFactory<C>
    where
        C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError>
            + Clone
            + Send
            + Sync,
    {
        MergeFactory {
            state_root: self.state_root,
            store,
            process_exec,
        }
    }
}

/// Repeatable `Factory` producing `MergeHandle<C>`.
#[derive(Clone)]
pub struct MergeFactory<C> {
    state_root: PathBuf,
    store: Arc<dyn MergeStorePort>,
    process_exec: C,
}

impl<C> Factory<MergeHandle<C>> for MergeFactory<C>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError>
        + Clone
        + Send
        + Sync,
{
    type Error = BootError;

    fn create(&self) -> Result<MergeHandle<C>, Self::Error> {
        Ok(MergeHandle {
            state_root: self.state_root.clone(),
            store: Arc::clone(&self.store),
            process_exec: self.process_exec.clone(),
        })
    }
}

/// Cohesive factory bundle returned by `Frozen::into_factories()` for `boot::register`.
#[derive(Clone, Debug)]
pub struct Factories {
    pub observer_exec: ObserverExecRecipe,
    pub ast_port: AstPortFactory,
    pub fs: FsFactory,
    pub delivery: DeliveryRecipe,
    pub merge: MergeRecipe,
}

/// Cohesive factory bundle returned by `boot::register_with` where every field
/// implements `Factory<T>` for uniform `Singleton` / `Transient` wrapping.
#[derive(Clone)]
pub struct GenericFactories<C, F> {
    pub observer_exec: ObserverExecFactory<C>,
    pub ast_port: AstPortFactory,
    pub fs: InjectedClientFactory<F>,
    pub delivery: DeliveryFactory<F>,
    pub merge: MergeFactory<C>,
}

/// Effect-free production registrar for `forge-work-publication`.
///
/// Validates `config` purely and stages recipes/factories declaring `requires`
/// on `process_exec`, `forge.work_publication.store`, and `forge.jenkins.client`.
/// Performs zero filesystem, subprocess, or network I/O.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            OBSERVER_EXEC_BINDING,
            AST_PORT_BINDING,
            FS_BINDING,
            DELIVERY_BINDING,
            MERGE_BINDING,
        ],
        &[PROCESS_EXEC_BINDING, STORE_BINDING, JENKINS_CLIENT_BINDING],
        Factories {
            observer_exec: ObserverExecRecipe {
                timeout_secs: config.observer_timeout_secs,
            },
            ast_port: AstPortFactory,
            fs: FsFactory {
                state_root: config.state_root.clone(),
                max_snapshot_bytes: config.max_snapshot_bytes,
            },
            delivery: DeliveryRecipe {
                state_root: config.state_root.clone(),
                source_limits: config.source_limits,
            },
            merge: MergeRecipe {
                state_root: config.state_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected `IoClient` and store doubles
/// directly (declares `requires: &[]`, every bundle field implements `Factory<T>`).
pub fn register_with<C, F>(
    config: Config,
    process_exec: C,
    fs: F,
    delivery_store: Arc<dyn DeliveryStorePort>,
    merge_store: Arc<dyn MergeStorePort>,
) -> Result<PreparedGroup<GenericFactories<C, F>>, BootError>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessOutput, Error = WorkerError>
        + Clone
        + Send
        + Sync,
    F: IoClient<
            Request = PublicationFsRequest,
            Response = PublicationFsResponse,
            Error = PublicationFsError,
        > + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[
            OBSERVER_EXEC_BINDING,
            AST_PORT_BINDING,
            FS_BINDING,
            DELIVERY_BINDING,
            MERGE_BINDING,
        ],
        &[],
        GenericFactories {
            observer_exec: ObserverExecFactory {
                client: process_exec.clone(),
                timeout_secs: config.observer_timeout_secs,
            },
            ast_port: AstPortFactory,
            fs: InjectedClientFactory { client: fs.clone() },
            delivery: DeliveryFactory {
                state_root: config.state_root.clone(),
                source_limits: config.source_limits,
                store: delivery_store,
                fs,
            },
            merge: MergeFactory {
                state_root: config.state_root,
                store: merge_store,
                process_exec,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{
        FakeStore, MemoryArtifactSource, MemoryPublicationFs, MemorySeed, StubExec,
    };
    use crate::jenkins_observer::ObserverExecute;
    use crate::verifier_parity::VerifierAstPort;
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};
    use serde_json::json;

    // Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad_cfg = Config::new("relative/not-absolute");
        assert!(matches!(
            register(bad_cfg),
            Err(BootError::Configuration(_))
        ));

        let nonexistent = PathBuf::from("/nonexistent/forge-work-publication-boot-test");
        let group = register(Config::new(&nonexistent))
            .expect("register must succeed without touching filesystem");
        let frozen = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .register(group)
            .unwrap()
            .freeze()
            .unwrap();
        let (((), _up), factories) = frozen.into_factories();
        let err = factories
            .fs
            .create()
            .expect_err("create must fail on nonexistent state_root");
        assert!(matches!(err, BootError::Construction(_)));
    }

    // Conformance Test 2: duplicate group/binding rejection preserves Registry
    #[test]
    fn conformance_duplicate_rejection_preserves_registry() {
        let reg = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .register(register(Config::default()).unwrap())
            .unwrap();

        let dup_group = reg
            .register(register(Config::default()).unwrap())
            .expect_err("duplicate group must be rejected");
        assert_eq!(
            dup_group.reason(),
            &RegistrationError::DuplicateGroup(GROUP_ID.into())
        );
        assert_eq!(dup_group.original().group_count(), 2);

        let reg = dup_group.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new(
                    "forge.work_publication.conflict",
                    &[OBSERVER_EXEC_BINDING],
                    &[],
                    (),
                )
                .unwrap(),
            )
            .expect_err("conflicting binding must be rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: OBSERVER_EXEC_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        assert_eq!(conflict.original().group_count(), 2);
        let frozen = conflict
            .into_parts()
            .0
            .freeze()
            .expect("registry preserved");
        assert_eq!(frozen.group_count(), 2);
    }

    // Conformance Test 3: missing or misordered requires fails at Registry::freeze()
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let missing = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("missing upstream bindings must fail at freeze");
        assert!(matches!(
            missing.reason(),
            ValidationError::MissingRequirement { group, .. } if group == GROUP_ID
        ));

        let misordered = Registry::new()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .expect_err("misordered upstream group must fail at freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let exec = StubExec::ok(0, br#"{"ok":true}"#, b"");
        let fs = MemoryPublicationFs::new();
        fs.seed_file("/var/lib/forge/publication/secret.json", b"{\"k\":1}");
        fs.seed_artifacts(
            "/var/lib/forge/publication/repo",
            MemoryArtifactSource::new(
                vec![("README.md".into(), "100644".into(), b"hello".to_vec())],
                SourceLimits::default(),
            )
            .unwrap(),
        );
        let store = FakeStore::new();
        store.push_merge_job(json!({"job_id": "m-1"}));
        store.push_delivery_job(json!({"job_id": "d-1", "transport_scope_id": "wf-1"}));

        let seed = MemorySeed {
            exec: exec.clone(),
            fs: fs.clone(),
            store: store.clone(),
        };
        let frozen = Registry::new()
            .register(memory::register(seed).unwrap())
            .unwrap()
            .register(register(Config::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();

        let (((), up), pub_factories) = frozen.into_factories();
        let exec_client = up.process_exec.create().unwrap();
        let store_handle = up.store.create().unwrap();
        let fs_client = up.fs.create().unwrap();

        let observer_provider = Singleton::new(
            pub_factories
                .observer_exec
                .bind(exec_client.clone())
                .create()
                .unwrap(),
        );
        let observer_out = observer_provider
            .acquire()
            .unwrap()
            .execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0)
            .unwrap();
        assert_eq!(observer_out, br#"{"ok":true}"#);

        let ast_provider = Transient::new(pub_factories.ast_port);
        let parsed = ast_provider.acquire().unwrap().parse(b"pass\n").unwrap();
        assert_eq!(parsed["_type"], "Module");

        let delivery_provider = Singleton::new(
            pub_factories
                .delivery
                .bind(store_handle.clone(), fs_client.clone())
                .create()
                .unwrap(),
        );
        let delivery = delivery_provider.acquire().unwrap();
        assert!(delivery.store.delivery_available("owner").unwrap());
        let resp = delivery
            .fs
            .execute(PublicationFsRequest::WriteDurableJson {
                path: PathBuf::from("/var/lib/forge/publication/receipt.json"),
                value: json!({"status": "ok"}),
                group: None,
                mode: 0o600,
            })
            .unwrap();
        assert!(matches!(resp, PublicationFsResponse::Written));

        let merge_provider = Transient::new(pub_factories.merge.bind(store_handle, exec_client));
        let merge_handle = merge_provider.acquire().unwrap();
        let claimed = merge_handle.store.merge_claim("w-1").unwrap().unwrap();
        assert_eq!(claimed["job_id"], "m-1");

        // Also verify single-crate register_with exposes uniform Factory<T> fields.
        let store_arc = Arc::new(FakeStore::new());
        let single_frozen = Registry::new()
            .register(
                register_with(Config::default(), exec, fs, store_arc.clone(), store_arc).unwrap(),
            )
            .unwrap()
            .freeze()
            .unwrap();
        let ((), generic) = single_frozen.into_factories();
        let obs_transient = Transient::new(generic.observer_exec);
        assert_eq!(
            obs_transient
                .acquire()
                .unwrap()
                .execute(&["/usr/bin/jenkins-obs".into()], &[], 5.0)
                .unwrap(),
            br#"{"ok":true}"#
        );
        let fs_singleton = Singleton::new(generic.fs.create().unwrap());
        assert!(matches!(
            fs_singleton
                .acquire()
                .unwrap()
                .execute(PublicationFsRequest::ReadPrivate {
                    path: PathBuf::from("/var/lib/forge/publication/secret.json"),
                    maximum: 1024,
                    owner: None,
                })
                .unwrap(),
            PublicationFsResponse::Bytes(_)
        ));
    }
}
