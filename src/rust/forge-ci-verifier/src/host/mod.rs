//! Normal protected execution lifecycle: admit, lock, capture, prepare, execute,
//! quiesce, seal actual artifacts, clean up, then durably commit the receipt.

mod coverage_inputs;
mod lifecycle;
pub(crate) mod execution;
mod phases;
mod test_evidence;
mod workspace_measurement;

#[cfg(test)]
mod tests;

pub use lifecycle::{public_main, VerificationHost};
