//! Actual root-owned portal export. Candidate stdout may locate an output only
//! inside the fixed isolated Cargo target.
//!
//! [`seal`] captures every regular payload after all build processes are
//! quiescent, then publishes the portal export atomically. The executable's
//! sole two-link exception is its exact owned Cargo alias.

mod seal;

pub(crate) use seal::{read_cargo_binary, seal_for_build};
pub use seal::{seal_portal_artifacts, ArtifactExport, ArtifactIdentity, ArtifactSealRequest};
