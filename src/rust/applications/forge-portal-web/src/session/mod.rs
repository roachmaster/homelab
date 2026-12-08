//! Single-operator browser session lifecycle (backed by `forge-web-host`) and
//! Portal-specific in-memory tab workspace leases.

mod state;
pub(crate) mod workspace;

#[cfg(test)]
mod tests;

pub(crate) use forge_web_host::session::random_token;
pub(crate) use state::Session;
