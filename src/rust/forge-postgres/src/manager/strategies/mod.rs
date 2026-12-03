//! Concrete CRUD plan strategies.

mod admin;
mod delete;
mod gpu_store;
mod insert;
mod jenkins_listener;
mod jenkins_store;
mod postfix_ledger;
mod read;
mod revision_update;
#[cfg(test)]
mod tests;

pub(super) use admin::prepare_admin;
pub(super) use delete::Delete;
pub(super) use insert::Insert;
pub(super) use read::Read;
pub(super) use revision_update::RevisionUpdate;

pub use postfix_ledger::{PgPostfixEventLock, PgPostfixLedger};

pub use jenkins_listener::PgJenkinsListener;

pub use jenkins_store::PgJenkinsStore;

pub use gpu_store::{job_from_json, DirectGpuStore};
