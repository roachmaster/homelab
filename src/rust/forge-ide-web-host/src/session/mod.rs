//! Single-operator browser session lifecycle and in-memory tab workspace leases.

mod state;
pub(crate) mod workspace;

#[cfg(test)]
mod tests;

pub(crate) use state::{random_token, Session};
