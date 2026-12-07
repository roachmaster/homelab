//! Studio store `IoClient` contract and the PostgreSQL adapter.

#[cfg(feature = "server")]
use forge_core::io_client::IoClient;
#[cfg(feature = "server")]
use forge_postgres::boot::DatabaseSessionFactory;

#[cfg(feature = "server")]
use super::error::StoreError;
#[cfg(feature = "server")]
use super::facade::Store;
use super::rows::BuildRow;

/// Prepared Studio store operation over `forge_game`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StudioStoreRequest {
    Submit {
        project: (String, String),
        revision: String,
        profile: String,
        intent: String,
        max_builds: i32,
        approved_revision: String,
        source_recipe: String,
    },
    Status {
        node_alias: String,
        project_alias: String,
        build_id: String,
        after_sequence: i32,
    },
    Cancel {
        project: (String, String),
        build_id: String,
    },
    Claim,
    Renew(Box<BuildRow>),
    Finish {
        claim: Box<BuildRow>,
        artifact: Option<(String, i64)>,
    },
}

/// Typed outcome from a `StudioStoreRequest`.
#[derive(Clone, Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "Keep the existing owned BuildRow response compatible without boxing each store reply"
)]
pub enum StudioStoreResponse {
    Build(Option<BuildRow>),
    LeaseUpdated(bool),
}

/// Production Studio PostgreSQL `IoClient` adapter wrapping `crate::store::Store`.
#[cfg(feature = "server")]
pub struct PgStudioStoreClient {
    store: Store,
}

#[cfg(feature = "server")]
impl PgStudioStoreClient {
    pub fn new(dsn: String) -> Self {
        Self {
            store: Store::new(dsn),
        }
    }

    pub fn with_sessions(sessions: DatabaseSessionFactory) -> Self {
        Self {
            store: Store::with_sessions(sessions),
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn into_store(self) -> Store {
        self.store
    }
}

#[cfg(feature = "server")]
impl IoClient for PgStudioStoreClient {
    type Request = StudioStoreRequest;
    type Response = StudioStoreResponse;
    type Error = StoreError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.store.execute(request)
    }
}

#[cfg(feature = "server")]
impl IoClient for Store {
    type Request = StudioStoreRequest;
    type Response = StudioStoreResponse;
    type Error = StoreError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request {
            StudioStoreRequest::Submit {
                project,
                revision,
                profile,
                intent,
                max_builds,
                approved_revision,
                source_recipe,
            } => self
                .submit(
                    &project,
                    &revision,
                    &profile,
                    &intent,
                    max_builds,
                    &approved_revision,
                    &source_recipe,
                )
                .map(|build| StudioStoreResponse::Build(Some(build))),
            StudioStoreRequest::Status {
                node_alias,
                project_alias,
                build_id,
                after_sequence,
            } => self
                .status(&(node_alias, project_alias), &build_id, after_sequence)
                .map(|b| StudioStoreResponse::Build(Some(b))),
            StudioStoreRequest::Cancel { project, build_id } => self
                .cancel(&project, &build_id)
                .map(|build| StudioStoreResponse::Build(Some(build))),
            StudioStoreRequest::Claim => self.claim().map(StudioStoreResponse::Build),
            StudioStoreRequest::Renew(claim) => {
                self.renew(&claim).map(StudioStoreResponse::LeaseUpdated)
            }
            StudioStoreRequest::Finish { claim, artifact } => self
                .finish(
                    &claim,
                    artifact
                        .as_ref()
                        .map(|(digest, size)| (digest.as_str(), *size)),
                )
                .map(StudioStoreResponse::LeaseUpdated),
        }
    }
}
