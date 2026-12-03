//! Typed PostgreSQL CRUD commands and their task entry point.

mod command;
mod run;
#[cfg(test)]
mod tests;

pub use command::{
    CrudAction, CrudError, CrudInput, CrudOperation, CrudOutcome, CrudRequest, CrudRow,
};
pub use run::CrudTask;
