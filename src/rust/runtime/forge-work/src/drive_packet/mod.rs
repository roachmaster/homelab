//! Capability-owned Google Drive packet notification contract, kernel admission
//! service, and `forge_kernel.outbox` JetStream relay adapter.

mod api;
mod relay;
mod service;
mod types;

#[cfg(test)]
mod tests;

pub use api::{accepted_response, decode, destination, failed, handles};
pub use relay::KernelOutboxAdapter;
pub use service::{DrivePacketDispatchPort, DrivePacketService};
pub use types::{
    DrivePacketAccepted, DrivePacketCommand, DrivePacketError, DrivePacketKind,
    DrivePacketManifest, DrivePacketNotifyInput, DrivePacketRoute, DRIVE_PACKET_MEDIA_TYPE,
    DRIVE_PACKET_NOTIFY_DESTINATION, MAC_DRIVE_INGEST_PROFILE, MAC_DRIVE_INGEST_QUEUE,
    MAC_DRIVE_INGEST_SUBJECT, MAX_REQUEST_BYTES,
};
