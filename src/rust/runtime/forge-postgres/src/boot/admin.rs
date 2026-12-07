//! Registers the administration task and its injected DAO client.

use crate::dao::AdminDao;
use crate::io_client::{AdminClient, CrudConnection, NativeAdminClient};
use crate::manager::AdminManager;
use crate::task::{AdminError, AdminTask};
#[cfg(any(test, feature = "test-doubles"))]
use forge_core::io_client::IoClient;
use forge_core::{bootstrap::PreparedGroup, provider::Factory};
use std::{convert::Infallible, path::PathBuf, sync::Arc};

pub use crate::manager::AdminGrant;

const ADMIN_GROUP: &str = "forge.postgres.admin";

#[derive(Clone)]
pub struct AdminConfig {
    grants: Vec<AdminGrant>,
    connection: Arc<CrudConnection>,
}

impl AdminConfig {
    pub fn new(
        config: tokio_postgres::Config,
        password_file: Option<PathBuf>,
        grants: Vec<AdminGrant>,
    ) -> Result<Self, AdminError> {
        if grants.is_empty()
            || grants.iter().any(|grant| {
                grant.subject.is_empty()
                    || grant.operations.is_empty()
                    || grant.target.qualified().is_err()
            })
        {
            return Err(AdminError::Invalid("invalid postgres_admin grant"));
        }
        let connection =
            super::connection::prepare(config, password_file, "homelab-mcp-postgres-admin")
                .ok_or(AdminError::Invalid("invalid postgres_admin connection"))?;
        Ok(Self { grants, connection })
    }
}

pub struct AdminFactory {
    config: AdminConfig,
    client: Arc<AdminClient>,
}

impl Factory<AdminTask> for AdminFactory {
    type Error = Infallible;

    fn create(&self) -> Result<AdminTask, Infallible> {
        let dao = AdminDao::new(
            Arc::clone(&self.client),
            Arc::clone(&self.config.connection),
        );
        Ok(AdminTask::new(AdminManager::new(
            self.config.grants.clone(),
            dao,
        )))
    }
}

pub fn register_admin(config: AdminConfig) -> PreparedGroup<AdminFactory> {
    register(config, Arc::new(NativeAdminClient))
}

#[cfg(any(test, feature = "test-doubles"))]
pub fn register_admin_with(
    config: AdminConfig,
    client: impl IoClient<
            Request = crate::io_client::AdminQuery,
            Response = crate::task::AdminOutcome,
            Error = AdminError,
        > + Send
        + Sync
        + 'static,
) -> PreparedGroup<AdminFactory> {
    register(config, Arc::new(client))
}

fn register(config: AdminConfig, client: Arc<AdminClient>) -> PreparedGroup<AdminFactory> {
    PreparedGroup::new(
        ADMIN_GROUP,
        &[ADMIN_GROUP],
        &[],
        AdminFactory { config, client },
    )
    .expect("fixed PostgreSQL administration registrar")
}
