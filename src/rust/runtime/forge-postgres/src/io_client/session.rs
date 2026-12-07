//! Scoped I/O for an adapter that retains one database session between requests.

use crate::error::AdapterError;

use super::{StatementClient, TransactionBody, TransactionMode};

/// Keeps independent statements and explicit transactions on the same session.
pub trait SessionClient: StatementClient + Send {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError>;
}

/// Supplies a fresh, configured session for each acquisition.
pub trait SessionProvider: Send + Sync {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError>;
}
