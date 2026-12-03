//! Configured CRUD authorization and pure strategy selection.

mod admin;
mod admin_plan;
mod catalog;
mod crud_strategy;
mod orchestrate;
mod policy;
pub(crate) mod strategies;
#[cfg(test)]
mod tests;

pub use admin::AdminGrant;
pub(crate) use admin::AdminManager;
pub(crate) use admin_plan::AdminPlan;
pub(crate) use crud_strategy::CrudPlan;
pub(crate) use orchestrate::CrudManager;
pub use policy::CrudGrant;
pub(crate) use policy::{configured_resource, ResourcePolicy};

pub mod work_store;
pub use work_store::{PgWorkStore, ReviewPolicy};

pub(crate) use strategies::work::work_catalog::{branch_row_dto, bridge_catalog, profile_label};
pub use strategies::work::work_catalog::{PgPolicyIdentity, PgWorkCatalog};

pub use strategies::PgPostfixLedger;

pub use strategies::{PgCiEventListener, PgCiEventStore};

pub use strategies::DirectGpuStore;

pub mod ci_event_store;
pub mod jenkins_store_adapter;
