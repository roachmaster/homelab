//! Ephemeral credentials and guarded real-process fixtures. Nothing is installed.

mod fixture;
mod harness;

pub use fixture::Fixture;
pub use harness::{binary, failure, run, success, Server};
