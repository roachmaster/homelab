//! Capability-owned Google Drive packet notification contract, kernel admission
//! service, and Mac mini claim/settle protocol. JetStream publication uses the
//! landed `kernel::KernelOutboxAdapter`.

mod api;
mod reaper;
mod service;
mod settlement_codec;
mod settlement_service;
mod settlement_types;
mod types;

#[cfg(test)]
mod reaper_tests;
#[cfg(test)]
mod slice_b_tests;
#[cfg(test)]
mod tests;

pub use crate::kernel::KernelOutboxAdapter;
pub use api::{accepted_response, decode, destination, dispatch_response, failed, handles};
pub use reaper::{
    DrivePacketReapDisposition, DrivePacketReapReport, DEFAULT_REAP_LIMIT, MAX_REAP_LIMIT,
};
pub use service::{DrivePacketDispatchPort, DrivePacketService};
pub use settlement_codec::{
    decode_claim_response, decode_settled_response, encode_claim_request, encode_settle_request,
};
pub use settlement_types::{
    DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketClaimedJob,
    DrivePacketDispatchOutcome, DrivePacketSettleInput, DrivePacketSettleOutcome,
    DrivePacketSettled, DrivePacketStepLog, DRIVE_PACKET_CLAIM_DESTINATION,
    DRIVE_PACKET_RECEIPT_MEDIA_TYPE, DRIVE_PACKET_SETTLE_DESTINATION,
};
pub use types::{
    fresh_drive_uuid, DrivePacketAccepted, DrivePacketCommand, DrivePacketError, DrivePacketKind,
    DrivePacketManifest, DrivePacketNotifyInput, DrivePacketRoute, DrivePacketUuid,
    DRIVE_PACKET_MEDIA_TYPE, DRIVE_PACKET_NOTIFY_DESTINATION, MAC_DRIVE_INGEST_PROFILE,
    MAC_DRIVE_INGEST_QUEUE, MAC_DRIVE_INGEST_SUBJECT, MAX_REQUEST_BYTES,
};
