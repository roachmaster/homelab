//! Studio loopback relay client, protocol admission, and factory.
//!
//! Portal selects the `relay` feature to dispatch through `StudioRelayFactory`.
//! The Studio `server` feature also exposes this module.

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
