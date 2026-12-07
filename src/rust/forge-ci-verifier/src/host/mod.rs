//! Normal protected execution lifecycle: admit, lock, capture, prepare, execute,
//! quiesce, seal actual artifacts, clean up, then durably commit the receipt.

mod lifecycle;
pub(crate) mod execution;
mod phases;
mod workspace_measurement;

#[cfg(test)]
mod tests;

pub use lifecycle::{public_main, VerificationHost};
