//! In-memory boot clients and registrar for `forge-studio`.

use super::*;
use crate::store::BuildRow;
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
            StudioStoreRequest::Submit { .. }
            | StudioStoreRequest::Cancel { .. }
            | StudioStoreRequest::Renew(_)
            | StudioStoreRequest::Finish { .. } => {
                Err(StoreError::rejected(501, "fixture_mutation_unscripted"))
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
) -> Result<PreparedGroup<GenericFactories<MemoryStudioStore, MemoryStudioArtifacts>>, BootError> {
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
