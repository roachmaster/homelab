//! Source preparation boundary. Candidate code is never run here.
//!
//! [`prepare`] imports the captured digest-bound bundle without checkout,
//! validates its object inventory, and materializes root-owned source with
//! exact writable output links.

mod prepare;

#[cfg(test)]
mod tests;

pub(crate) use prepare::{
    check_clean, classify_prepare_failure, observe, prepare, trusted_environment, validate_tree,
    SealedSource, SourcePreparation,
};
