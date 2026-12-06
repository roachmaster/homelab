//! Typed construction and synchronous acquisition, independent of routing.
//!
//! No global lookup, pool, async cleanup or application dependency-graph runtime.

mod contracts;
mod scopes;
#[cfg(test)]
mod tests;

pub use contracts::{Factory, InstanceProvider};
pub use scopes::{OwnedLease, Singleton, Transient};
