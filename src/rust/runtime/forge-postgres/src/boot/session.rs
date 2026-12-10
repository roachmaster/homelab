//! Selects and acquires sessions for worker, reconciler, and adapter roles.

use crate::config::PgConfig;
use crate::dao::DatabaseSession;
use crate::error::AdapterError;
use crate::io_client::{
    NativeTransactionClient, SessionProvider, StatementClient, StatementProvider, TransactionBody,
    TransactionClient, TransactionMode,
};
use forge_core::provider::Factory;
use std::sync::Arc;

#[derive(Clone)]
pub struct DatabaseSessionFactory {
    config: PgConfig,
    provider: Arc<dyn SessionProvider>,
    kernel_dual_write: bool,
}

impl DatabaseSessionFactory {
    /// Stages the native strategy without contacting the database.
    pub fn new(config: PgConfig) -> Self {
        let provider = Arc::new(NativeTransactionClient::new(config.clone()));
        Self::with_transport(config, provider).with_kernel_dual_write(true)
    }

    pub(crate) fn gpu(config: PgConfig) -> Self {
        let provider = Arc::new(NativeTransactionClient::gpu(config.clone()));
        Self::with_transport(config, provider)
    }

    /// Compose the normal runtime admission check over the selected transport.
    pub fn with_transport(config: PgConfig, provider: Arc<dyn SessionProvider>) -> Self {
        let selected = Arc::new(super::schema_sessions::RuntimeSessions::new(
            &config, provider,
        ));
        Self::with_provider(config, selected)
    }

    /// Stages an explicit session provider with the same role configuration.
    pub fn with_provider(config: PgConfig, provider: Arc<dyn SessionProvider>) -> Self {
        Self {
            config,
            provider,
            kernel_dual_write: false,
        }
    }

    /// Explicitly toggle single-transaction `forge_kernel` dual-write on acquired sessions.
    pub fn with_kernel_dual_write(mut self, enabled: bool) -> Self {
        self.kernel_dual_write = enabled;
        self
    }

    pub const fn is_kernel_dual_write(&self) -> bool {
        self.kernel_dual_write
    }

    pub fn config(&self) -> &PgConfig {
        &self.config
    }
}

impl Factory<DatabaseSession> for DatabaseSessionFactory {
    type Error = AdapterError;

    fn create(&self) -> Result<DatabaseSession, AdapterError> {
        Ok(DatabaseSession::new(
            self.config.clone(),
            self.provider.acquire()?,
        )
        .with_kernel_dual_write(self.kernel_dual_write))
    }
}

/// Both DAO ports acquire the same selected, role-scoped session for the operation.
impl StatementProvider for DatabaseSessionFactory {
    fn acquire(&self) -> Result<Box<dyn StatementClient>, AdapterError> {
        Ok(self.provider.acquire()?)
    }
}

impl TransactionClient for DatabaseSessionFactory {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        self.provider.acquire()?.transaction(mode, body)
    }
}

/// Acquires a single role-scoped session using the normal boot recipe.
pub fn open_session(config: PgConfig) -> Result<DatabaseSession, AdapterError> {
    DatabaseSessionFactory::new(config).create()
}
