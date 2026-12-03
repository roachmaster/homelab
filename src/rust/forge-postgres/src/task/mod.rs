//! Typed PostgreSQL CRUD commands and their task entry point.

mod admin;
mod command;
mod run;
#[cfg(test)]
mod tests;

pub(crate) use admin::identifier as admin_identifier;
pub use admin::{
    AdminAction, AdminColumn, AdminColumnType, AdminError, AdminInput, AdminKeyValue,
    AdminOperation, AdminOutcome, AdminRequest, AdminTarget, AdminTask,
};
pub use command::{
    CrudAction, CrudError, CrudInput, CrudOperation, CrudOutcome, CrudRequest, CrudRow,
};
pub use run::CrudTask;

pub mod inference_runs;
pub mod proxy;
