//! Mac mini pod executor for staged Google Drive packets (`Plan`, `CandidateTest`,
//! and `PullRequest`) over `FsOps` and `IoClient` subprocess boundaries.

mod config;
mod executor;
mod process_port;

#[cfg(test)]
mod tests;

pub use config::DriveIngestExecutorConfig;
pub use executor::DrivePacketPodExecutor;
pub use process_port::{
    DriveIngestCommandOutput, DriveIngestCommandRequest, SystemDriveIngestProcess,
};
