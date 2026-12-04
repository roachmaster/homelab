//! Selects the transaction provider used by the PostgreSQL workflow and work DAOs.

use crate::config::PgConfig;
use crate::io_client::{NativeTransactionClient, StatementProvider, TransactionClient};
use std::sync::Arc;

pub(crate) fn native_transactions(config: PgConfig) -> Arc<dyn TransactionClient> {
    Arc::new(NativeTransactionClient::new(config))
}

pub(crate) fn native_statements(config: PgConfig) -> Arc<dyn StatementProvider> {
    Arc::new(NativeTransactionClient::new(config))
}
