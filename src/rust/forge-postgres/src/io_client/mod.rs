//! Client contract used by the PostgreSQL CRUD DAO.

mod request;
mod strategies;
#[cfg(test)]
mod tests;

#[cfg(any(test, feature = "test-doubles"))]
pub use request::CrudParameter;
#[cfg(not(any(test, feature = "test-doubles")))]
pub(crate) use request::CrudParameter;
pub use request::CrudQuery;
pub(crate) use request::{CrudClient, CrudConnection};
#[cfg(test)]
pub(crate) use strategies::ScriptedCrudClient;
pub(crate) use strategies::{open, NativeCrudClient};
