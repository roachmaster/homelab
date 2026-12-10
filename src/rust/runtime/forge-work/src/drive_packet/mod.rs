//! Capability-owned Google Drive packet notification contract and kernel admission
//! service. JetStream publication uses the landed `kernel::KernelOutboxAdapter`.

mod api;
mod service;
mod types;

#[cfg(test)]
mod tests;

pub use crate::kernel::KernelOutboxAdapter;
pub use api::{accepted_response, decode, destination, failed, handles};
pub use service::{DrivePacketDispatchPort, DrivePacketService};
pub use types::{
    DrivePacketAccepted, DrivePacketCommand, DrivePacketError, DrivePacketKind,
    DrivePacketManifest, DrivePacketNotifyInput, DrivePacketRoute, DRIVE_PACKET_MEDIA_TYPE,
    DRIVE_PACKET_NOTIFY_DESTINATION, MAC_DRIVE_INGEST_PROFILE, MAC_DRIVE_INGEST_QUEUE,
    MAC_DRIVE_INGEST_SUBJECT, MAX_REQUEST_BYTES,
};
