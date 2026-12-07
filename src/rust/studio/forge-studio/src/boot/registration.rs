//! Artifact client and service registration.
//!
//! The store `IoClient` lives in `crate::store` and is re-exported here so
//! `boot::StudioStoreRequest`, `boot::StudioStoreResponse`, and
//! `boot::PgStudioStoreClient` stay stable.

use crate::artifact::path_ok;
use crate::store::StoreError;
#[cfg(feature = "server")]
use forge_clients::boot::{FacadeProvider, FACADE_BINDING};
#[cfg(feature = "server")]
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::PreparedGroup;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::path::PathBuf;

pub use super::config::{BootError, Config};
#[cfg(feature = "server")]
pub use crate::store::PgStudioStoreClient;
pub use crate::store::{StudioStoreRequest, StudioStoreResponse};

pub const GROUP_ID: &str = "forge.studio";
pub const STORE_BINDING: &str = "forge.studio.store";
pub const ARTIFACT_BINDING: &str = "forge.studio.artifact";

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

/// Repeatable `Factory` for `PgStudioStoreClient`.
#[cfg(feature = "server")]
#[derive(Clone)]
pub struct StoreFactory {
    pub(super) dsn: String,
}

#[cfg(feature = "server")]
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
#[cfg(feature = "server")]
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
#[cfg(feature = "server")]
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

/// Facade-bound factory bundle returned by [`register_with_facade`].
#[cfg(feature = "server")]
#[derive(Clone)]
pub struct FacadeFactories {
    pub store: StoreFactory,
    pub artifact: ArtifactFactory,
}

#[cfg(feature = "server")]
impl FacadeFactories {
    pub fn build_preview(
        &self,
        facade: &FacadeProvider,
        repository: &std::path::Path,
        revision: &str,
        directory: &str,
    ) -> Result<Vec<u8>, String> {
        crate::artifact::build_with_facade(facade, repository, revision, directory)
    }
}

/// Effect-free facade registrar requiring `forge.clients.facade` and `forge.clients.process`
/// at `Registry::freeze()`.
#[cfg(feature = "server")]
pub fn register_with_facade(config: Config) -> Result<PreparedGroup<FacadeFactories>, BootError> {
    config.validate()?;
    PreparedGroup::new(
        GROUP_ID,
        &[STORE_BINDING, ARTIFACT_BINDING],
        &[FACADE_BINDING, CLIENT_PROCESS_BINDING],
        FacadeFactories {
            store: StoreFactory { dsn: config.dsn },
            artifact: ArtifactFactory {
                artifact_root: config.artifact_root,
            },
        },
    )
    .map_err(BootError::Registration)
}

#[cfg(any(test, feature = "test-doubles"))]
#[path = "memory.rs"]
pub mod memory;
