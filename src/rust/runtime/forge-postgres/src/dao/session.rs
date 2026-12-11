//! Typed DAO operations over a selected session client.

use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{
    complete_transaction, DatabaseRow, SessionClient, Statement, StatementClient, StatementResult,
    TransactionMode,
};
use crate::tx::Tx;
use serde_json::Value;
use tokio_postgres::types::{FromSqlOwned, ToSql};

/// An acquired session whose driver is selected by the boot factory.
pub struct DatabaseSession {
    config: PgConfig,
    client: Box<dyn SessionClient>,
    kernel_dual_write: bool,
}

impl DatabaseSession {
    pub(crate) fn new(config: PgConfig, client: Box<dyn SessionClient>) -> Self {
        Self {
            config,
            client,
            kernel_dual_write: false,
        }
    }

    pub fn with_kernel_dual_write(mut self, enabled: bool) -> Self {
        self.kernel_dual_write = enabled;
        self
    }

    pub const fn is_kernel_dual_write(&self) -> bool {
        self.kernel_dual_write
    }

    /// Opens a normally configured session through the boot factory.
    pub fn connect(config: PgConfig) -> Result<Self, AdapterError> {
        crate::boot::open_session(config)
    }

    pub fn config(&self) -> &PgConfig {
        &self.config
    }

    pub fn in_tx<T>(
        &mut self,
        body: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, AdapterError>,
    ) -> Result<T, AdapterError> {
        complete_transaction(body, |callback| {
            self.client.transaction(TransactionMode::Default, callback)
        })
    }

    /// Runs `body` under `REPEATABLE READ` snapshot isolation, retrying boundedly on PostgreSQL
    /// serialization conflicts (`40001`, e.g. a concurrent same-token lease renewal committing
    /// between a pre-clear lease snapshot read and the legacy `FOR UPDATE` lock).
    pub(crate) fn in_repeatable_read_tx_retrying<T>(
        &mut self,
        mut body: impl FnMut(&mut Tx<'_, '_>) -> Result<T, AdapterError>,
    ) -> Result<T, AdapterError> {
        const MAX_SERIALIZATION_ATTEMPTS: usize = 5;
        let mut attempt = 0usize;
        loop {
            attempt += 1;
            let result = complete_transaction(&mut body, |callback| {
                self.client
                    .transaction(TransactionMode::RepeatableRead, callback)
            });
            match result {
                Ok(value) => return Ok(value),
                Err(err)
                    if attempt < MAX_SERIALIZATION_ATTEMPTS
                        && matches!(
                            &err,
                            AdapterError::OutcomeConflict(msg)
                                if msg.to_ascii_lowercase().contains("could not serialize access")
                        ) =>
                {
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
    }

    pub fn query_rows(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<DatabaseRow>, AdapterError> {
        Tx::new(self.client.as_mut()).query_rows(sql, parameters)
    }

    pub fn execute_count(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<u64, AdapterError> {
        Tx::new(self.client.as_mut()).execute_count(sql, parameters)
    }

    pub fn call_scalar<T: FromSqlOwned>(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<T>, AdapterError> {
        Tx::new(self.client.as_mut()).call_scalar(sql, parameters)
    }

    pub fn call_void(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<(), AdapterError> {
        self.execute_count(sql, parameters).map(|_| ())
    }

    pub fn call_json(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<Value>, AdapterError> {
        self.call_scalar(sql, parameters)
    }

    pub fn call_bool(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<bool, AdapterError> {
        self.call_scalar(sql, parameters)
            .map(|value| value.unwrap_or(false))
    }

    pub fn call_text(
        &mut self,
        sql: &str,
        parameters: &[&(dyn ToSql + Sync)],
    ) -> Result<Option<String>, AdapterError> {
        self.call_scalar(sql, parameters)
    }
}

impl StatementClient for DatabaseSession {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.client.execute(request)
    }
}
