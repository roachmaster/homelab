//! Studio catalog, project admission and dispatch (studio.py's
//! Catalog and Service). Errors are (status, code) pairs mirroring
//! the Python Rejected exception; database failures map to 503 at
//! the handler, as psycopg2.Error does.

mod admission;
mod catalog;
mod dispatch;
mod json;

#[cfg(test)]
mod tests;

pub use admission::{alias_ok, build_id_ok, intent_ok, revision_ok, Rejected};
pub use catalog::{Catalog, Project, PROFILE};
pub use dispatch::Service;
pub use json::parse_strict_json;
