//! Effect-free CRUD configuration, registrar and capability factory.

use crate::dao::CrudDao;
use crate::io_client::{CrudClient, CrudConnection, NativeCrudClient};
use crate::manager::{configured_resource, CrudManager, ResourcePolicy};
use crate::task::{CrudError, CrudTask};
use forge_core::bootstrap::PreparedGroup;
#[cfg(any(test, feature = "test-doubles"))]
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::{
    collections::{BTreeMap, BTreeSet},
    convert::Infallible,
    path::PathBuf,
    sync::Arc,
};

pub use crate::manager::CrudGrant;

const CRUD_GROUP: &str = "forge.postgres.crud";

/// Validated resource and connection configuration. Construction performs no I/O.
#[derive(Clone)]
pub struct CrudConfig {
    connection: Arc<CrudConnection>,
    grants: Vec<CrudGrant>,
    resources: BTreeMap<String, ResourcePolicy>,
}

impl std::fmt::Debug for CrudConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CrudConfig")
            .field("grant_count", &self.grants.len())
            .finish_non_exhaustive()
    }
}

impl CrudConfig {
    /// Binds a trusted connection profile and validated subject/owner grants.
    pub fn new(
        profile: &str,
        config: tokio_postgres::Config,
        password_file: Option<PathBuf>,
        grants: Vec<CrudGrant>,
    ) -> Result<Self, CrudError> {
        let connection = super::connection::prepare(config, password_file, "forge-postgres-crud")
            .ok_or(CrudError::Invalid)?;
        if grants.is_empty() {
            return Err(CrudError::Invalid);
        }
        let mut resources = BTreeMap::new();
        let mut unique = BTreeSet::new();
        for grant in &grants {
            if grant.owner.is_empty()
                || grant.owner.len() > 128
                || grant.owner.contains('\0')
                || grant.subject.is_empty()
                || grant.operations.is_empty()
                || !grant
                    .operations
                    .iter()
                    .all(|op| unique.insert((&grant.subject, &grant.resource, *op)))
            {
                return Err(CrudError::Invalid);
            }
            if !resources.contains_key(&grant.resource) {
                resources.insert(
                    grant.resource.clone(),
                    configured_resource(&grant.resource, profile)?,
                );
            }
        }
        Ok(Self {
            connection,
            grants,
            resources,
        })
    }
}

pub struct CrudFactory {
    config: CrudConfig,
    client: Arc<CrudClient>,
}

impl Factory<CrudTask> for CrudFactory {
    type Error = Infallible;

    fn create(&self) -> Result<CrudTask, Infallible> {
        let dao = CrudDao::new(
            Arc::clone(&self.client),
            Arc::clone(&self.config.connection),
        );
        Ok(CrudTask::new(CrudManager::new(
            self.config.resources.clone(),
            self.config.grants.clone(),
            dao,
        )))
    }
}

pub fn register_crud(config: CrudConfig) -> PreparedGroup<CrudFactory> {
    register(config, Arc::new(NativeCrudClient))
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn register_crud_with(
    config: CrudConfig,
    client: impl IoClient<
            Request = crate::io_client::CrudQuery,
            Response = Vec<crate::task::CrudRow>,
            Error = CrudError,
        > + Send
        + Sync
        + 'static,
) -> PreparedGroup<CrudFactory> {
    register(config, Arc::new(client))
}

fn register(config: CrudConfig, client: Arc<CrudClient>) -> PreparedGroup<CrudFactory> {
    PreparedGroup::new(
        CRUD_GROUP,
        &[CRUD_GROUP],
        &[],
        CrudFactory { config, client },
    )
    .expect("fixed CRUD registrar")
}
