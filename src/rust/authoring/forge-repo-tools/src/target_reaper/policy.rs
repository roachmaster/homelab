//! Typed configuration, four-tier eviction policy contracts, and pure Cargo
//! target authenticity and hashed test-executable classifiers.

use crate::error::RepoToolError;
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

/// Standard `CACHEDIR.TAG` header written by Cargo at the root of every build target tree.
pub const CACHEDIR_TAG_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

/// Default high-water byte ceiling for a single workspace checkout (24 GiB).
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 24 * 1024 * 1024 * 1024;
/// Default low-water eviction target once high-water trips (18 GiB).
pub const DEFAULT_LOW_WATER_BYTES: u64 = 18 * 1024 * 1024 * 1024;
/// Default quiescence fence protecting targets with writes in the last 15 minutes.
pub const DEFAULT_ACTIVE_GRACE_SECS: u64 = 900;
/// Default TTL for fat linked test executables under `<profile>/deps/` (1 hour).
pub const DEFAULT_TEST_BIN_TTL_SECS: u64 = 3600;
/// Default TTL for `<profile>/incremental/` session directories (6 hours).
pub const DEFAULT_INCREMENTAL_TTL_SECS: u64 = 21600;
/// Default TTL for stale `<profile>/deps/` and `<profile>/build/` artifacts (72 hours).
pub const DEFAULT_MAX_AGE_SECS: u64 = 259200;

/// Execution mode for `reap_cargo_targets`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReapMode {
    DryRun,
    Enforce,
}

/// Eviction tier responsible for reclaiming a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReapTier {
    CoverageScratch,
    RedundantTargetDir,
    LinkedTestBinary,
    IncrementalCache,
    ExpiredArtifact,
    HighWaterEviction,
}

/// Reason a discovered candidate directory was left completely untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkippedTargetReason {
    SymlinkRejected,
    SourceModuleDirectory,
    MissingCargoSignature,
    ActiveBuildWithinGrace,
}

/// Audit entry for an untouched candidate directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedTargetRecord {
    pub path: PathBuf,
    pub reason: SkippedTargetReason,
}

/// Audit entry for a reclaimed file or directory (or planned reclamation in `DryRun`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReapActionRecord {
    pub path: PathBuf,
    pub tier: ReapTier,
    pub reclaimed_bytes: u64,
    pub is_dir: bool,
}

/// Validated configuration for `reap_cargo_targets`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetReapConfig {
    pub scan_roots: Vec<PathBuf>,
    pub canonical_target: Option<PathBuf>,
    pub max_total_bytes: u64,
    pub low_water_bytes: u64,
    pub active_grace_secs: u64,
    pub test_bin_ttl_secs: u64,
    pub incremental_ttl_secs: u64,
    pub max_age_secs: u64,
    pub reap_redundant_targets: bool,
    pub mode: ReapMode,
}

impl Default for TargetReapConfig {
    fn default() -> Self {
        Self {
            scan_roots: Vec::new(),
            canonical_target: None,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            low_water_bytes: DEFAULT_LOW_WATER_BYTES,
            active_grace_secs: DEFAULT_ACTIVE_GRACE_SECS,
            test_bin_ttl_secs: DEFAULT_TEST_BIN_TTL_SECS,
            incremental_ttl_secs: DEFAULT_INCREMENTAL_TTL_SECS,
            max_age_secs: DEFAULT_MAX_AGE_SECS,
            reap_redundant_targets: true,
            mode: ReapMode::DryRun,
        }
    }
}

impl TargetReapConfig {
    pub fn for_scan_root(scan_root: impl Into<PathBuf>, mode: ReapMode) -> Self {
        Self {
            scan_roots: vec![scan_root.into()],
            mode,
            ..Self::default()
        }
    }

    pub fn validate(&self) -> Result<(), RepoToolError> {
        if self.scan_roots.is_empty() {
            return Err(RepoToolError::Config(
                "target reaper requires at least one --scan-root".into(),
            ));
        }
        for root in &self.scan_roots {
            validate_clean_absolute_path(root, "scan_root")?;
        }
        if let Some(canon) = &self.canonical_target {
            validate_clean_absolute_path(canon, "canonical_target")?;
        }
        if self.max_total_bytes == 0 {
            return Err(RepoToolError::Config(
                "max_total_bytes must be greater than zero".into(),
            ));
        }
        if self.low_water_bytes == 0 || self.low_water_bytes > self.max_total_bytes {
            return Err(RepoToolError::Config(format!(
                "low_water_bytes ({}) must be in 1..=max_total_bytes ({})",
                self.low_water_bytes, self.max_total_bytes
            )));
        }
        Ok(())
    }
}

fn validate_clean_absolute_path(path: &Path, label: &str) -> Result<(), RepoToolError> {
    if path.as_os_str().is_empty()
        || !path.is_absolute()
        || path.components().any(|c| c == Component::ParentDir)
    {
        return Err(RepoToolError::Config(format!(
            "{label} {:?} must be an explicit absolute path without `..` segments",
            path
        )));
    }
    Ok(())
}

/// Deterministic summary receipt emitted by `reap_cargo_targets`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetReapReport {
    pub mode: ReapMode,
    pub max_total_bytes: u64,
    pub low_water_bytes: u64,
    pub targets_discovered: usize,
    pub targets_reaped: usize,
    pub skipped: Vec<SkippedTargetRecord>,
    pub actions: Vec<ReapActionRecord>,
    pub bytes_before: u64,
    pub bytes_reclaimed: u64,
    pub bytes_after: u64,
    pub files_removed: usize,
    pub dirs_removed: usize,
    pub within_ceiling: bool,
}

/// Verify that `CACHEDIR.TAG` begins with the canonical Cargo cache directory signature.
pub fn is_authentic_cargo_target_header(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.lines()
        .next()
        .is_some_and(|line| line.trim_end() == CACHEDIR_TAG_SIGNATURE)
}

/// Identify fat linked Cargo test/bin executables in `<profile>/deps/` (`<stem>-<16hex>`)
/// while preserving `.rlib`, `.rmeta`, `.d`, and proc-macro `.so`/`.dylib` libraries.
pub fn is_hashed_linked_test_binary(file_name: &str, executable: bool) -> bool {
    if !executable {
        return false;
    }
    let Some((stem, hash)) = file_name.rsplit_once('-') else {
        return false;
    };
    !stem.is_empty()
        && !stem.contains('.')
        && hash.len() == 16
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Protect tracked Rust source modules named `target` (such as `ide/forge-remote/src/target`).
pub(super) fn is_source_module_target_path(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()) == Some("target")
        && path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            == Some("src")
}

/// Identify temporary coverage build trees (`*-llvm-target`, `llvm-cov-target`, etc.).
pub(super) fn is_coverage_scratch_dir_name(name: &str) -> bool {
    matches!(
        name,
        "llvm-cov-target" | "llvm-target" | "cargo-target" | "consumer-target"
    ) || name.ends_with("-llvm-target")
}

pub(super) fn is_candidate_target_dir_name(name: &str) -> bool {
    name == "target" || is_coverage_scratch_dir_name(name)
}
