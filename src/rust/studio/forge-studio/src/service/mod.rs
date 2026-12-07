//! Studio catalog, project admission and dispatch (studio.py's
//! Catalog and Service). Errors are (status, code) pairs mirroring
//! the Python Rejected exception; database failures map to 503 at
//! the handler, as psycopg2.Error does.

mod admission;
#[cfg(feature = "server")]
mod catalog;
#[cfg(feature = "server")]
mod dispatch;
mod json;

#[cfg(test)]
mod tests;

pub use admission::{alias_ok, build_id_ok, intent_ok, revision_ok, Rejected};
#[cfg(feature = "server")]
pub use catalog::{Catalog, Project, PROFILE};
#[cfg(feature = "server")]
pub use dispatch::Service;
pub use json::parse_strict_json;
