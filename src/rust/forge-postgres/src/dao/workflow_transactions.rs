//! Runs DAO statements through one selected transaction client.

use crate::error::AdapterError;
use crate::io_client::{execute_transaction, TransactionClient, TransactionMode};
use crate::tx::Tx;
use forge_work::WorkError;
use std::sync::Arc;

pub(crate) struct WorkflowTransactions {
    client: Arc<dyn TransactionClient>,
}

impl WorkflowTransactions {
    pub(crate) fn new(client: Arc<dyn TransactionClient>) -> Self {
        Self { client }
    }

    pub(crate) fn client(&self) -> Arc<dyn TransactionClient> {
        self.client.clone()
    }

    pub(crate) fn run<T>(
        &self,
        mode: TransactionMode,
        body: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, AdapterError>,
    ) -> Result<T, AdapterError> {
        execute_transaction(self.client.as_ref(), mode, body)
    }

    pub(crate) fn run_work<T>(
        &self,
        mode: TransactionMode,
        body: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, WorkError>,
    ) -> Result<T, WorkError> {
        let mut rejection = None;
        let result = self.run(mode, |tx| {
            body(tx).map_err(|error| {
                rejection = Some(error);
                AdapterError::Protocol("forge-work: parked WorkError".into())
            })
        });
        result.map_err(|error| rejection.unwrap_or_else(|| WorkError::store(error.to_string())))
    }
}
