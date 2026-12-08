//! Host OS environment boundary for [`crate::verifier::VerificationHost`].
//!
//! Production injects [`NativeHostEnv`], which performs direct root/UID/GID,
//! `/opt/forge-ci`, `/run/forge-ci`, `/tmp`, `chown`, lock, and monotonic clock
//! operations. Tests and harnesses inject [`memory::MemoryHostEnv`] to drive
//! full verification runs inside an unprivileged temporary root without
//! requiring UID 0, system users, or `/opt` / `/run` / `/tmp` writes.

mod native;

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;

pub(crate) mod locks;

#[cfg(test)]
mod tests;

pub use native::{HostEnv, HostEnvRequest, HostEnvResponse, NativeHostEnv, ResolvedAccounts};
