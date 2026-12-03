//! Client contract used by the PostgreSQL CRUD DAO.

mod admin_request;
mod database_row;
mod request;
mod statements;
mod strategies;
#[cfg(test)]
mod tests;
mod transactions;

pub use admin_request::AdminQuery;
pub(crate) use admin_request::{AdminClient, AdminExecution, BoundDelete, ExactDelete};
#[cfg(any(test, feature = "test-doubles"))]
pub use request::CrudParameter;
#[cfg(not(any(test, feature = "test-doubles")))]
pub(crate) use request::CrudParameter;
pub use request::CrudQuery;
pub(crate) use request::{CrudClient, CrudConnection};
pub use strategies::open;
#[cfg(test)]
pub(crate) use strategies::ScriptedCrudClient;
pub(crate) use strategies::{NativeAdminClient, NativeCrudClient};

#[cfg(any(test, feature = "test-doubles"))]
pub use database_row::FixtureColumn;
pub use database_row::{Column, ColumnError, DatabaseRow};
pub use statements::{
    Statement, StatementClient, StatementKind, StatementProvider, StatementResult,
};
pub(crate) use strategies::{NativeStatements, NativeTransactionClient};
pub(crate) use transactions::execute_transaction;
pub use transactions::{TransactionBody, TransactionClient, TransactionMode};

pub use strategies::PgSession;

#[cfg(test)]
pub(crate) use tests::scripted_workflow::{ScriptedReads, ScriptedTransactions, Step};
