//! Forge gateway for authenticated PostgreSQL administration and row CRUD.

mod admin;
mod gateway;
mod rows;

pub use gateway::Config;
pub(crate) use gateway::{dispatch, DispatchReply, Tasks};
