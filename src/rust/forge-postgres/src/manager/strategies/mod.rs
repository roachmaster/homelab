//! Concrete CRUD plan strategies.

mod admin;
mod ci_event_listener;
mod ci_event_store;
mod delete;
pub mod gpu_store;
pub(crate) mod inference_runs;
mod insert;
pub mod postfix_ledger;
mod read;
mod revision_update;
#[cfg(test)]
mod tests;

pub(super) use admin::prepare_admin;
pub(super) use delete::Delete;
pub(super) use insert::Insert;
pub(super) use read::Read;
pub(super) use revision_update::RevisionUpdate;

pub use postfix_ledger::PgPostfixLedger;

pub use ci_event_listener::PgCiEventListener;

pub use ci_event_store::PgCiEventStore;

pub use gpu_store::DirectGpuStore;

pub(crate) mod context;
pub(crate) mod delivery;
pub(crate) mod work;
pub(crate) mod worker;
