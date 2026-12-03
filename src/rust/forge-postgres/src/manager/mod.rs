//! Configured CRUD authorization and pure strategy selection.

mod admin;
mod admin_plan;
mod catalog;
mod crud_strategy;
mod orchestrate;
mod policy;
mod strategies;
#[cfg(test)]
mod tests;

pub use admin::AdminGrant;
pub(crate) use admin::AdminManager;
pub(crate) use admin_plan::AdminPlan;
pub(crate) use crud_strategy::CrudPlan;
pub(crate) use orchestrate::CrudManager;
pub use policy::CrudGrant;
pub(crate) use policy::{configured_resource, ResourcePolicy};
