//! Bounded Cargo target cache reaper over a narrow filesystem `IoClient` port.
//!
//! Enforces a four-tier eviction policy across persistent workspace volumes:
//! redundant peer `target/` trees and stale coverage scratch directories,
//! fat linked test executables and `incremental/` caches, TTL-expired artifacts,
//! and deterministic high-water/low-water byte ceilings, while fencing active builds.

pub mod engine;
pub mod policy;
pub mod port;

pub use engine::reap_cargo_targets;
pub use policy::{
    is_authentic_cargo_target_header, is_hashed_linked_test_binary, ReapActionRecord, ReapMode,
    ReapTier, SkippedTargetReason, SkippedTargetRecord, TargetReapConfig, TargetReapReport,
    CACHEDIR_TAG_SIGNATURE, DEFAULT_ACTIVE_GRACE_SECS, DEFAULT_INCREMENTAL_TTL_SECS,
    DEFAULT_LOW_WATER_BYTES, DEFAULT_MAX_AGE_SECS, DEFAULT_MAX_TOTAL_BYTES,
    DEFAULT_TEST_BIN_TTL_SECS,
};
pub use port::{
    MemoryTargetReapFs, ReapEntryKind, ReapEntryStat, SystemTargetReapFs, TargetReapFsRequest,
    TargetReapFsResponse,
};

#[cfg(test)]
mod tests;
