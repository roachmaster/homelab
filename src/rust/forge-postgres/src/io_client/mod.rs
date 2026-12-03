//! Client contract used by the PostgreSQL CRUD DAO.

mod admin_request;
mod request;
mod strategies;
#[cfg(test)]
mod tests;

pub use admin_request::AdminQuery;
pub(crate) use admin_request::{AdminClient, AdminExecution, BoundDelete, ExactDelete};
#[cfg(any(test, feature = "test-doubles"))]
pub use request::CrudParameter;
#[cfg(not(any(test, feature = "test-doubles")))]
pub(crate) use request::CrudParameter;
pub use request::CrudQuery;
pub(crate) use request::{CrudClient, CrudConnection};
pub use strategies::open;
#[cfg(test)]
pub(crate) use strategies::ScriptedCrudClient;
pub(crate) use strategies::{NativeAdminClient, NativeCrudClient};
