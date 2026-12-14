//! Observational stage-event boundary. Candidate output never changes a verdict.
//!
//! [`emit`] captures supervisor identity before candidate execution, then sends
//! best-effort stage events. Transport failure cannot change checks, their
//! ordering, or the verdict.

mod emit;

#[cfg(test)]
mod tests;

pub use emit::StageRequest;
pub(crate) use emit::{StageEmitter, StageTransport};

mod evidence;
pub use evidence::{Stage1EvidenceDelivery, Stage1EvidenceRecorder};
