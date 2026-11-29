//! Standard `boot` module for `forge-studio`.
//!
//! Wraps `store.rs` (`StudioStoreRequest` `IoClient`) and `artifact.rs`
//! (`StudioArtifactRequest` `IoClient`) behind `StoreFactory` and
//! `ArtifactFactory`, validates pure `Config`, exposes effect-free `register`
//! and `register_with`, and provides in-memory doubles under `boot::memory`.

use crate::artifact::path_ok;
use crate::store::{BuildRow, Store, StoreError};
use forge_core::bootstrap::{PreparedGroup, RegistrationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::error::Error;
use std::fmt;
use std::path::{Component, PathBuf};

pub const GROUP_ID: &str = "forge.studio";
pub const STORE_BINDING: &str = "forge.studio.store";
pub const ARTIFACT_BINDING: &str = "forge.studio.artifact";

/// Prepared Studio store operation over `forge_game`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StudioStoreRequest {
    Status {
        node_alias: String,
        project_alias: String,
        build_id: String,
        after_sequence: i32,
    },
    Claim,
}

/// Typed outcome from a `StudioStoreRequest`.
#[derive(Clone, Debug)]
pub enum StudioStoreResponse {
    Build(Option<BuildRow>),
}

/// Production Studio PostgreSQL `IoClient` adapter wrapping `crate::store::Store`.
pub struct PgStudioStoreClient {
    store: Store,
}

impl PgStudioStoreClient {
    pub fn new(dsn: String) -> Self {
        Self {
            store: Store::new(dsn),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }
}

impl IoClient for PgStudioStoreClient {
    type Request = StudioStoreRequest;
    type Response = StudioStoreResponse;
    type Error = StoreError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            StudioStoreRequest::Status {
                node_alias,
                project_alias,
                build_id,
                after_sequence,
            } => self
                .store
                .status(&(node_alias, project_alias), &build_id, after_sequence)
                .map(|b| StudioStoreResponse::Build(Some(b))),
            StudioStoreRequest::Claim => self.store.claim().map(StudioStoreResponse::Build),
        }
    }
}

/// Prepared Studio artifact read/validate request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StudioArtifactRequest {
    ReadPreviewFile { build_id: String, rel_path: String },
    Exists { build_id: String },
}

/// Typed outcome from a `StudioArtifactRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StudioArtifactResponse {
    Bytes(Vec<u8>),
    Exists(bool),
}

/// Production Studio artifact filesystem `IoClient`.
#[derive(Clone, Debug)]
pub struct SystemStudioArtifacts {
    artifact_root: PathBuf,
}

impl SystemStudioArtifacts {
    pub fn new(artifact_root: PathBuf) -> Self {
        Self { artifact_root }
    }

    pub fn artifact_root(&self) -> &std::path::Path {
        &self.artifact_root
    }
}

impl IoClient for SystemStudioArtifacts {
    type Request = StudioArtifactRequest;
    type Response = StudioArtifactResponse;
    type Error = BootError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            StudioArtifactRequest::ReadPreviewFile { build_id, rel_path } => {
                if !path_ok(&rel_path) {
                    return Err(BootError::Configuration("invalid preview path".into()));
                }
                let path = self.artifact_root.join(&build_id).join(&rel_path);
                std::fs::read(&path)
                    .map(StudioArtifactResponse::Bytes)
                    .map_err(|err| {
                        BootError::Construction(format!("read {}: {err}", path.display()))
                    })
            }
            StudioArtifactRequest::Exists { build_id } => Ok(StudioArtifactResponse::Exists(
                self.artifact_root.join(build_id).exists(),
            )),
        }
    }
}

/// Pure startup configuration for `forge-studio`.
#[derive(Clone)]
pub struct Config {
    pub dsn: String,
    pub artifact_root: PathBuf,
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("dsn", &"<redacted>")
            .field("artifact_root", &self.artifact_root)
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            dsn: "postgresql://forge_studio@127.0.0.1:5432/forge_game".into(),
            artifact_root: PathBuf::from("/var/lib/forge/studio/artifacts"),
        }
    }
}

impl Config {
    pub fn new(dsn: impl Into<String>, artifact_root: impl Into<PathBuf>) -> Self {
        Self {
            dsn: dsn.into(),
            artifact_root: artifact_root.into(),
        }
    }

    pub fn validate(&self) -> Result<(), BootError> {
        if self.dsn.trim().is_empty() {
            return Err(BootError::Configuration("dsn must not be empty".into()));
        }
        if !self.artifact_root.is_absolute()
            || self.artifact_root.as_os_str().is_empty()
            || self
                .artifact_root
                .components()
                .any(|c| c == Component::ParentDir)
        {
            return Err(BootError::Configuration(
                "artifact_root must be an absolute path without parent segments".into(),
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
            Self::Configuration(msg) => write!(f, "studio configuration error: {msg}"),
            Self::Registration(err) => write!(f, "studio registration error: {err}"),
            Self::Construction(msg) => write!(f, "studio construction error: {msg}"),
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

/// Repeatable `Factory` for `PgStudioStoreClient`.
#[derive(Clone)]
pub struct StoreFactory {
    dsn: String,
}

impl Factory<PgStudioStoreClient> for StoreFactory {
    type Error = BootError;

    fn create(&self) -> Result<PgStudioStoreClient, Self::Error> {
        Ok(PgStudioStoreClient::new(self.dsn.clone()))
    }
}

/// Repeatable `Factory` for `SystemStudioArtifacts`.
///
/// Validates `artifact_root` exists as a real directory only at `create()`.
#[derive(Clone, Debug)]
pub struct ArtifactFactory {
    artifact_root: PathBuf,
}

impl Factory<SystemStudioArtifacts> for ArtifactFactory {
    type Error = BootError;

    fn create(&self) -> Result<SystemStudioArtifacts, Self::Error> {
        let meta = std::fs::symlink_metadata(&self.artifact_root).map_err(|err| {
            BootError::Construction(format!(
                "artifact_root {} unavailable: {err}",
                self.artifact_root.display()
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(BootError::Construction(format!(
                "artifact_root {} must be a real directory",
                self.artifact_root.display()
            )));
        }
        Ok(SystemStudioArtifacts::new(self.artifact_root.clone()))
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
    pub store: StoreFactory,
    pub artifact: ArtifactFactory,
}

/// Cohesive factory bundle returned by `boot::register_with`.
#[derive(Clone, Debug)]
pub struct GenericFactories<S, A> {
    pub store: InjectedFactory<S>,
    pub artifact: InjectedFactory<A>,
}

/// Effect-free production registrar for `forge-studio`.
pub fn register(config: Config) -> Result<PreparedGroup<Factories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[STORE_BINDING, ARTIFACT_BINDING],
        &[],
        Factories {
            store: StoreFactory { dsn: config.dsn },
            artifact: ArtifactFactory {
                artifact_root: config.artifact_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

/// Single-crate component registrar accepting injected store and artifact doubles.
pub fn register_with<S, A>(
    config: Config,
    store: S,
    artifact: A,
) -> Result<PreparedGroup<GenericFactories<S, A>>, BootError>
where
    S: IoClient<Request = StudioStoreRequest, Response = StudioStoreResponse, Error = StoreError>
        + Clone,
    A: IoClient<
            Request = StudioArtifactRequest,
            Response = StudioArtifactResponse,
            Error = BootError,
        > + Clone,
{
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[STORE_BINDING, ARTIFACT_BINDING],
        &[],
        GenericFactories {
            store: InjectedFactory { value: store },
            artifact: InjectedFactory { value: artifact },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    pub const MEMORY_GROUP_ID: &str = "forge.studio.memory";

    /// In-memory `StudioStoreRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct MemoryStudioStore {
        builds: Arc<Mutex<BTreeMap<String, BuildRow>>>,
    }

    impl MemoryStudioStore {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn seed_build(&self, build: BuildRow) {
            self.builds
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(build.build_id.clone(), build);
        }
    }

    impl IoClient for MemoryStudioStore {
        type Request = StudioStoreRequest;
        type Response = StudioStoreResponse;
        type Error = StoreError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let builds = self.builds.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                StudioStoreRequest::Status { build_id, .. } => {
                    Ok(StudioStoreResponse::Build(builds.get(&build_id).cloned()))
                }
                StudioStoreRequest::Claim => {
                    Ok(StudioStoreResponse::Build(builds.values().next().cloned()))
                }
            }
        }
    }

    type ArtifactEntries = Arc<Mutex<BTreeMap<(String, String), Vec<u8>>>>;

    /// In-memory `StudioArtifactRequest` `IoClient` double.
    #[derive(Clone, Default, Debug)]
    pub struct MemoryStudioArtifacts {
        files: ArtifactEntries,
    }

    impl MemoryStudioArtifacts {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn seed(&self, build_id: impl Into<String>, rel_path: impl Into<String>, bytes: &[u8]) {
            self.files
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert((build_id.into(), rel_path.into()), bytes.to_vec());
        }
    }

    impl IoClient for MemoryStudioArtifacts {
        type Request = StudioArtifactRequest;
        type Response = StudioArtifactResponse;
        type Error = BootError;

        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            let files = self.files.lock().unwrap_or_else(|p| p.into_inner());
            match request {
                StudioArtifactRequest::ReadPreviewFile { build_id, rel_path } => {
                    if !path_ok(&rel_path) {
                        return Err(BootError::Configuration("invalid preview path".into()));
                    }
                    files
                        .get(&(build_id, rel_path))
                        .cloned()
                        .map(StudioArtifactResponse::Bytes)
                        .ok_or_else(|| BootError::Construction("artifact not found".into()))
                }
                StudioArtifactRequest::Exists { build_id } => Ok(StudioArtifactResponse::Exists(
                    files.keys().any(|(id, _)| id == &build_id),
                )),
            }
        }
    }

    #[derive(Clone, Default, Debug)]
    pub struct MemorySeed {
        pub store: MemoryStudioStore,
        pub artifact: MemoryStudioArtifacts,
    }

    /// Stage in-memory doubles under `STORE_BINDING` and `ARTIFACT_BINDING`.
    pub fn register(
        seed: MemorySeed,
    ) -> Result<PreparedGroup<GenericFactories<MemoryStudioStore, MemoryStudioArtifacts>>, BootError>
    {
        PreparedGroup::new(
            MEMORY_GROUP_ID,
            &[STORE_BINDING, ARTIFACT_BINDING],
            &[],
            GenericFactories {
                store: InjectedFactory { value: seed.store },
                artifact: InjectedFactory {
                    value: seed.artifact,
                },
            },
        )
        .map_err(BootError::Registration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::memory::{MemorySeed, MemoryStudioArtifacts, MemoryStudioStore};
    use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
    use forge_core::provider::{InstanceProvider, Singleton, Transient};

    fn sample_build(id: &str) -> BuildRow {
        BuildRow {
            build_id: id.into(),
            node_alias: "mc".into(),
            project_alias: "game".into(),
            revision: "abc".into(),
            profile: "web".into(),
            source_recipe: "cook".into(),
            intent_key: "ik-1".into(),
            state: "ready".into(),
            attempts: 1,
            attempt_token: None,
            artifact_digest: None,
            artifact_bytes: Some(128),
            events: Vec::new(),
        }
    }

    // Conformance Test 1: register() performs zero I/O
    #[test]
    fn conformance_register_performs_zero_io() {
        let bad = Config::new("", "/var/lib/forge/studio");
        assert!(matches!(register(bad), Err(BootError::Configuration(_))));

        let cfg = Config::new(
            "postgresql://forge_studio@127.0.0.1:5432/forge_game",
            "/nonexistent/forge-studio-artifacts",
        );
        let group = register(cfg).expect("register succeeds with zero I/O");
        let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
        let ((), f) = frozen.into_factories();
        assert!(matches!(
            f.artifact.create(),
            Err(BootError::Construction(_))
        ));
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
        let reg = dup.into_parts().0;
        let conflict = reg
            .register(
                PreparedGroup::new("forge.studio.conflict", &[ARTIFACT_BINDING], &[], ()).unwrap(),
            )
            .expect_err("conflicting binding rejected");
        assert_eq!(
            conflict.reason(),
            &RegistrationError::BindingConflict {
                binding: ARTIFACT_BINDING.into(),
                owner: GROUP_ID.into(),
            }
        );
        assert_eq!(conflict.into_parts().0.freeze().unwrap().group_count(), 1);
    }

    // Conformance Test 3: downstream consumer requiring Studio bindings fails when missing/misordered
    #[test]
    fn conformance_missing_or_misordered_requires_fails_at_freeze() {
        let consumer = || {
            PreparedGroup::new(
                "forge.studio.test_consumer",
                &["forge.studio.test_consumer.out"],
                &[STORE_BINDING, ARTIFACT_BINDING],
                (),
            )
            .unwrap()
        };
        let missing = Registry::new()
            .register(consumer())
            .unwrap()
            .freeze()
            .expect_err("missing studio bindings fails freeze");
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
            .expect_err("misordered studio group fails freeze");
        assert!(matches!(
            misordered.reason(),
            ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
        ));
    }

    // Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
    #[test]
    fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
        let store = MemoryStudioStore::new();
        store.seed_build(sample_build("b-1"));
        let artifact = MemoryStudioArtifacts::new();
        artifact.seed("b-1", "index.html", b"<html>ok</html>");

        let frozen = Registry::new()
            .register(register_with(Config::default(), store, artifact).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        let ((), f) = frozen.into_factories();
        let store_prov = Singleton::new(f.store.create().unwrap());
        let resp = store_prov
            .acquire()
            .unwrap()
            .execute(StudioStoreRequest::Status {
                node_alias: "mc".into(),
                project_alias: "game".into(),
                build_id: "b-1".into(),
                after_sequence: 0,
            })
            .unwrap();
        assert!(matches!(resp, StudioStoreResponse::Build(Some(b)) if b.state == "ready"));

        let art_prov = Transient::new(f.artifact);
        let html = art_prov
            .acquire()
            .unwrap()
            .execute(StudioArtifactRequest::ReadPreviewFile {
                build_id: "b-1".into(),
                rel_path: "index.html".into(),
            })
            .unwrap();
        assert_eq!(
            html,
            StudioArtifactResponse::Bytes(b"<html>ok</html>".to_vec())
        );

        let mem = Registry::new()
            .register(memory::register(MemorySeed::default()).unwrap())
            .unwrap()
            .freeze()
            .unwrap();
        assert_eq!(mem.group_count(), 1);
    }
}
