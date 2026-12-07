//! Trusted exact-tree main updates (work_merge): the
//! GitHubExactTreeMergeProvider and the MergeWorker. Native
//! agents never receive this port.

mod identity;
mod ports;
mod provider;
mod worker;

pub use identity::merge_sha;
pub use ports::{
    MergeBranchPort, MergeNativeCiPort, MergeProviderPort, MergeRepairPort, MergeReservation,
    MergeSourceSyncPort,
};
pub use provider::GitHubExactTreeMergeProvider;
pub use worker::MergeWorker;

#[cfg(test)]
#[path = "merge_test.rs"]
mod tests;
