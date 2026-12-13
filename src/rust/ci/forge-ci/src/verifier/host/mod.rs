//! Normal protected execution lifecycle: admit, lock, capture, prepare, execute,
//! quiesce, seal actual artifacts, clean up, then durably commit the receipt.

mod checkout_coverage;
mod coverage_inputs;
pub use checkout_coverage::measure_checkout_coverage;
pub(crate) mod execution;
mod lifecycle;
mod peer_coverage;
mod phases;
mod test_evidence;
mod workspace_measurement;

#[cfg(test)]
mod tests;

pub use lifecycle::{public_main, VerificationHost};

#[cfg(test)]
pub(crate) use tests::order2_fixture_receipt;
