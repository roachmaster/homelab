//! Supervisor-owned Cargo cache for a verifier run.
//!
//! Snapshot primitives, the session lease, journalled publication, and the
//! fixed compatibility profile. Candidate data never selects cache roots,
//! scope, or a publication decision.

pub mod cache;
pub(crate) mod profile;
pub mod publication;
pub mod session;

#[cfg(test)]
mod tests;
