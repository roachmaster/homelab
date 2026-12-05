//! Binds external workflow transactions to owner-scoped PostgreSQL statements.

mod scope;
pub(crate) use scope::scoped_external;
pub use scope::PgExternalTxFactory;

mod attempt_evidence;
mod retry_events;
mod sql;

#[cfg(test)]
#[allow(unused_imports)]
use sql::{bind, col_type, is_int4_column, placeholder, Params, Ty};

mod tx;

#[cfg(test)]
#[path = "tests/bindings.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/external_tx_offline.rs"]
mod offline_tests;
