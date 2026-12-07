//! Native execution and test-owned scripted execution.

mod admin;
mod connection;
mod held_query;
mod native;
mod notifications;
mod proxy_notifications;
mod proxy_query;
mod schema_check;
#[cfg(test)]
mod scripted;
mod session;
#[cfg(test)]
mod tests;
mod transaction;
mod workflow_transaction;

pub(crate) use admin::NativeAdminClient;
pub use connection::open;
pub(crate) use native::NativeCrudClient;
#[cfg(test)]
pub(crate) use scripted::ScriptedCrudClient;

pub(crate) use workflow_transaction::NativeTransactionClient;

pub(crate) use held_query::NativeHeldRead;

pub(crate) use notifications::NativeWakeProvider;

pub(crate) use proxy_query::PgProxyDatabase;
