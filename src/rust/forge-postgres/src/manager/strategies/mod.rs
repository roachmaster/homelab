//! Concrete CRUD plan strategies.

mod admin;
mod delete;
mod insert;
mod read;
mod revision_update;
#[cfg(test)]
mod tests;

pub(super) use admin::prepare_admin;
pub(super) use delete::Delete;
pub(super) use insert::Insert;
pub(super) use read::Read;
pub(super) use revision_update::RevisionUpdate;
