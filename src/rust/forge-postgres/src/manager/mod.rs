//! Configured CRUD authorization and pure strategy selection.

mod catalog;
mod crud_strategy;
mod orchestrate;
mod policy;
mod strategies;
#[cfg(test)]
mod tests;

pub(crate) use crud_strategy::CrudPlan;
pub(crate) use orchestrate::CrudManager;
pub use policy::CrudGrant;
pub(crate) use policy::{configured_resource, ResourcePolicy};
