//! Mac mini JetStream consumer (`FORGE_TASKS` / `mac-drive-ingest`), runner
//! `/forge/v1/dispatch` claim+settle HTTP client, and pod execution composition.

mod broker;
mod client;
mod config;
mod worker;

#[cfg(test)]
mod tests;

pub use broker::{JetStreamMacDriveBroker, MacDriveBrokerPort, MacDriveDelivery};
pub use client::{DrivePacketClientPort, HttpDrivePacketClient};
pub use config::MacDriveWorkerConfig;
pub use worker::{MacDriveIngestWorker, MacDriveTurnOutcome};
