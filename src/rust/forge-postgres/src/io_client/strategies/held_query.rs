//! Holds the evidence transaction on a dedicated native session.

use super::session::NativeSession;
use crate::config::PgConfig;
use crate::io_client::{HeldObservation, HeldQuery, HeldReadClient};

pub(crate) struct NativeHeldRead {
    config: PgConfig,
}

impl NativeHeldRead {
    pub(crate) fn new(config: PgConfig) -> Self {
        Self { config }
    }
}

struct TransactionGuard(NativeSession);

impl Drop for TransactionGuard {
    fn drop(&mut self) {
        let (client, runtime) = self.0.raw();
        let _ = runtime.block_on(client.batch_execute("ROLLBACK"));
    }
}

impl HeldReadClient for NativeHeldRead {
    fn acquire(&self, query: HeldQuery<'_>) -> Result<Option<HeldObservation>, String> {
        let guard = TransactionGuard(
            NativeSession::connect(self.config.clone()).map_err(|error| error.to_string())?,
        );
        let (client, runtime) = guard.0.raw();
        let row = runtime
            .block_on(async {
                client.batch_execute("BEGIN").await?;
                client.batch_execute("SET LOCAL lock_timeout='4s'").await?;
                client
                    .batch_execute("SET LOCAL statement_timeout='10s'")
                    .await?;
                super::schema_check::check(client, &self.config.user).await?;
                client
                    .query_opt(query.sql, query.parameters)
                    .await
                    .map_err(crate::error::AdapterError::from)
            })
            .map_err(|error| error.to_string())?;
        let Some(row) = row else {
            return Ok(None);
        };
        Ok(Some(HeldObservation {
            value: row.try_get(0).map_err(|error| error.to_string())?,
            guard: Box::new(guard),
        }))
    }
}
