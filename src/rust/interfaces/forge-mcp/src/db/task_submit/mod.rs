//! Authenticated MCP ingress to the native runner's work submission route.

mod submitter;
mod transport;

#[cfg(test)]
mod tests;

pub use submitter::Config;
pub(crate) use submitter::{identifier, tool_json, valid_endpoint, Submitter};
pub(crate) use transport::RunnerSubmitClient;
pub use transport::{SubmitClient, SubmitRequest, SubmitResponse, SubmitTransportError};
