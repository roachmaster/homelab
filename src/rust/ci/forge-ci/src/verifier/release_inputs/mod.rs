//! Release-input capture boundary. Candidate output may name an asset location
//! only inside the fixed isolated build; the installed verifier selects roles,
//! paths, and the package inventory.
//!
//! [`capture`] runs the declared role builds, then seals the portal export and
//! the distribution inventory together once the protected build UID is quiescent.

mod capture;

#[cfg(test)]
mod tests;

pub(crate) use capture::build;
pub use capture::{capture_for_policy, capture_release_artifacts};
