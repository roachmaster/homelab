//! Typed, transport-neutral request/response values for the first Forge core slice.
//!
//! This module owns no business enum, serialization, authentication or dispatch.

mod admission;
mod envelope;
mod error;
mod header;
#[cfg(test)]
mod tests;

pub use admission::AdmissionPolicy;
pub use envelope::{Envelope, Payload, Response};
pub use error::{AdmissionDenied, HeaderError};
pub use header::{Header, ResponseHeader, RouteKey, MAX_TOKEN_BYTES};
