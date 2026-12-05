//! PostgreSQL statement, session, and subscription client contracts.

mod admin_request;
mod database_row;
mod held_query;
mod notifications;
mod proxy_notifications;
mod proxy_query;
mod request;
mod session;
mod statements;
mod strategies;
pub mod task_notification;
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
pub(crate) use strategies::NativeTransactionClient;
pub(crate) use transactions::{complete_transaction, execute_transaction};
pub use transactions::{TransactionBody, TransactionClient, TransactionMode};

pub use crate::dao::DatabaseSession as PgSession;
pub use session::{SessionClient, SessionProvider};

#[cfg(test)]
pub(crate) use tests::scripted_workflow::{ScriptedReads, ScriptedTransactions, Step};

pub(crate) use held_query::{HeldObservation, HeldQuery, HeldReadClient};
pub(crate) use strategies::NativeHeldRead;

pub(crate) use notifications::{Wake, WakeChannel, WakeProvider, WakeSubscription};
pub(crate) use strategies::NativeWakeProvider;

pub(crate) use proxy_notifications::{ProxyNotice, ProxyNotificationClient};
pub(crate) use proxy_query::ProxyQueryClient;
pub use proxy_query::{ProxyAudit, ProxyQuery, ProxyRows};
pub(crate) use strategies::PgProxyDatabase;

pub mod error;

#[cfg(any(test, feature = "pg-fixture"))]
#[path = "tests/pg_fixture.rs"]
pub mod pg_fixture;

#[cfg(any(test, feature = "test-doubles"))]
#[path = "tests/workspace_fixture.rs"]
pub mod workspace_fixture;

#[cfg(any(test, feature = "test-doubles"))]
#[path = "tests/control_fixture.rs"]
pub mod control_fixture;
