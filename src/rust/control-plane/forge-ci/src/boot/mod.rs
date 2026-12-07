//! Registration surfaces for both components of the CI package.

pub use crate::service::boot as service;
pub use crate::verifier::boot as verifier;

#[cfg(test)]
mod tests;
