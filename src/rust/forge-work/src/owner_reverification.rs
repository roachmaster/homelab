//! work_owner_reverification.py: explicit owner-only
//! verification recovery; no automatic or model authority.
//! The original published artifact and all previous receipts
//! remain authoritative. Manual verification counts honestly
//! exceed the automatic retry allowance; this private
//! capability changes only admission to one exact append
//! operation. Never called by the automatic coordinator.

mod authority;
mod chain;
mod contract;
mod failure;
mod recover;
mod replay;
mod support;

pub use authority::BoundOwnerVerificationAuthority;
pub use contract::{request_digest, source_key, CHECKS, POLICY, SOURCE, STATUS, V1};
pub use failure::failed_ci;
pub use recover::recover;
pub use replay::replay;
