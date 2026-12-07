//! Requests and outcomes for a single statement on an acquired transaction.

use super::DatabaseRow;
use crate::error::AdapterError;
use tokio_postgres::types::ToSql;

/// A prepared statement with borrowed parameters from its caller.
pub struct Statement<'a> {
    pub sql: &'a str,
    pub parameters: &'a [&'a (dyn ToSql + Sync)],
    pub kind: StatementKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StatementKind {
    OptionalRow,
    Rows,
    Execute,
}

pub enum StatementResult {
    OptionalRow(Option<DatabaseRow>),
    Rows(Vec<DatabaseRow>),
    Affected(u64),
}

/// The statement client borrows the same acquired transaction for the whole operation.
pub trait StatementClient {
    fn execute(&mut self, statement: Statement<'_>) -> Result<StatementResult, AdapterError>;
}

/// Acquires a scoped connection for independently committed reads.
pub trait StatementProvider: Send + Sync {
    fn acquire(&self) -> Result<Box<dyn StatementClient>, AdapterError>;
}
