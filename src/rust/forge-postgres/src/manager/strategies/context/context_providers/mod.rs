//! Peer, review, and workspace provider strategies.

mod build;
mod lease;
mod peer;
mod review;
#[cfg(test)]
#[path = "tests/validation.rs"]
mod tests;
mod workspace;

pub use crate::boot::worker_contexts::{
    peer_context_factory, review_context_factory, workspace_factory, ConnectFn,
};
pub use build::{BuildContextProvider, BuildFailure};
pub use peer::PeerContextProvider;
pub use review::ReviewContextProvider;
pub use workspace::{CandidateSources, SourceRevisions};
