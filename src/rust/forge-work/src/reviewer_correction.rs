//! work_reviewer_correction.py: bounded reviewer-only
//! correction of a genuine incomplete approval. The provider
//! owns database transitions, not reviewer execution: it
//! resumes the same read-only task through the decision
//! port; the ordinary worker publishes a new real attempt
//! before the coordinator can decide anything about the
//! source.
//!
//! correct() runs inside the caller's transaction (the
//! verdict path's, or the owner resume's); the resume revalidates its typed
//! authority and writes on that same transaction and locked rows.

mod authority;
mod command;
mod digests;
mod policy;
mod provider;
mod support;

pub use policy::{CORRECTION_POLICY, MAX_CORRECTIONS, LEGACY_REASON};
pub(crate) use digests::resume_intent_digest;
pub use authority::BoundReviewerCorrectionAuthority;
pub use command::ReviewerCorrectionResume;
pub use provider::ReviewerCorrectionProvider;

#[cfg(test)]
#[path = "reviewer_correction_test.rs"]
mod tests;
