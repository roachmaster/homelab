//! Shared validation for declared CRUD identifiers and request values.

mod fields;
mod identifier;
mod service_dns;
#[cfg(test)]
mod tests;

pub(crate) use fields::{valid_fields, FIELD_BYTES};
pub(crate) use identifier::quote_identifier;
pub(crate) use service_dns::is_service_dns;

pub mod work_common;
pub(crate) mod workspace_snapshot;
