//! Selects the transaction provider used by the PostgreSQL workflow and work DAOs.

use crate::config::PgConfig;
use crate::io_client::{NativeTransactionClient, StatementProvider, TransactionClient};
use std::sync::Arc;

pub(crate) fn native_transactions(config: PgConfig) -> Arc<dyn TransactionClient> {
    runtime_sessions(config)
}

pub(crate) fn native_statements(config: PgConfig) -> Arc<dyn StatementProvider> {
    runtime_sessions(config)
}

fn runtime_sessions(config: PgConfig) -> Arc<super::schema_sessions::RuntimeSessions> {
    let raw = Arc::new(NativeTransactionClient::new(config.clone()));
    Arc::new(super::schema_sessions::RuntimeSessions::new(&config, raw))
}
