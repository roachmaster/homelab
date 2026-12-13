//! Mac mini JetStream consumer (`FORGE_TASKS` / `mac-drive-ingest`), runner
//! `/forge/v1/dispatch` claim+settle HTTP client, and pod execution composition.

mod broker;
mod client;
mod config;
mod hygiene;
mod worker;

#[cfg(test)]
mod hygiene_tests;
#[cfg(test)]
mod tests;

pub use broker::{JetStreamMacDriveBroker, MacDriveBrokerPort, MacDriveDelivery};
pub use client::{DrivePacketClientPort, HttpDrivePacketClient};
pub use config::MacDriveWorkerConfig;
pub use hygiene::{
    ensure_deploy_key, ensure_mac_drive_hygiene, ensure_mirror_remote, extract_ssh_identity_file,
    DeployKeyStatus, MacDriveHygieneError, MacDriveHygieneReport, MacDriveHygieneSpec,
    MirrorRemoteEnsureOutcome,
};
pub use worker::{MacDriveIngestWorker, MacDriveTurnOutcome};
