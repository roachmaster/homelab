//! Studio loopback relay client, protocol admission, and factory (server-only).
//!
//! Moves the Studio `/v1/dispatch` relay out of `forge-ide-web-host` into
//! `forge-studio` behind the `server` feature so the portal host delegates
//! through a typed `Factory<StudioRelay>` without owning Studio wire validation.

mod config;
mod protocol;
mod transport;

#[cfg(test)]
mod tests;

pub use config::{https_authority, RelayConfigError, StudioConfig};
pub use protocol::{
    is_destination, ProjectGrant, StudioRelay, StudioRelayFactory, MAX_REQUEST_BYTES,
};
pub use transport::{
    LoopbackHttpTransport, RelayRejection, RelayTransportRequest, RelayTransportResponse,
    MAX_RESPONSE_BYTES,
};
