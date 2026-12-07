//! Owner-scoped transaction acquisition for workflow DAOs.

use crate::{error::AdapterError, tx::Tx};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransactionMode {
    Default,
    RepeatableRead,
}

pub type TransactionBody<'a> = dyn FnMut(&mut Tx<'_, '_>) -> Result<(), AdapterError> + 'a;

/// Supplies one transaction for a DAO callback and commits only on success.
pub trait TransactionClient: Send + Sync {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError>;
}

pub(crate) fn execute_transaction<T>(
    client: &dyn TransactionClient,
    mode: TransactionMode,
    action: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    complete_transaction(action, |callback| client.execute(mode, callback))
}

pub(crate) fn complete_transaction<T>(
    action: impl FnOnce(&mut Tx<'_, '_>) -> Result<T, AdapterError>,
    run: impl FnOnce(&mut TransactionBody<'_>) -> Result<(), AdapterError>,
) -> Result<T, AdapterError> {
    let mut action = Some(action);
    let mut result = None;
    run(&mut |tx| {
        let run = action.take().ok_or_else(invalid_callback)?;
        result = Some(run(tx)?);
        Ok(())
    })?;
    result.ok_or_else(invalid_callback)
}

fn invalid_callback() -> AdapterError {
    AdapterError::Protocol("transaction client must execute its callback exactly once".into())
}
