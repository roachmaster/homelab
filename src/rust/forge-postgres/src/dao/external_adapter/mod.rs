//! The ExternalTx port over injected transactions (F6): the
//! forge_external_workflow.* tables plus the coding_* reads
//! the external process manager interleaves, rows rendered
//! through to_jsonb in the Python dict shape. Also the
//! ExternalWorkDAO (work_external.py) over the same port and
//! the PgExternalWorkflow composition the host binds.

mod scope;
pub(crate) use scope::scoped_external;
pub use scope::PgExternalTxFactory;

mod attempt_evidence;
mod dao;
mod retry_events;
mod sql;

#[cfg(test)]
#[allow(unused_imports)]
use sql::{bind, col_type, is_int4_column, placeholder, Params, Ty};

mod tx;

pub use dao::{ExternalWorkDAO, PgExternalWorkflow};

#[cfg(test)]
#[path = "tests/bindings.rs"]
mod tests;
