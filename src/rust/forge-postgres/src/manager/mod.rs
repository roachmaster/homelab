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

mod work_store;
pub use work_store::{PgWorkStore, ReviewPolicy};

mod work_catalog;
pub(crate) use work_catalog::{branch_row_dto, bridge_catalog, profile_label};
pub use work_catalog::{PgPolicyIdentity, PgWorkCatalog};

pub use strategies::{PgPostfixEventLock, PgPostfixLedger};

pub use strategies::{PgJenkinsListener, PgJenkinsStore};

pub use strategies::{job_from_json, DirectGpuStore};
