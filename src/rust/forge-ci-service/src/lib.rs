//! Loopback Rust verifier microservice (`forge-ci-service`) replacing Jenkins
//! queueing, monotonic run numbers, supervised execution around
//! `forge-native-ci-check`, and read-only build history.

pub mod config;
pub mod ledger;
pub mod manifest;
pub mod supervisor;

pub use config::{ConfigError, ServiceConfig};
pub use ledger::{
    compare_with_jenkins, DurableLedger, EnqueueRequest, JenkinsShadowVerdict, LedgerError,
    RunRecord, RunStatus, ShadowComparison, Verdict, LEDGER_VERSION,
};
pub use manifest::{
    build_manifest_contract, canonical_json_bytes, sha256_hex, validate_manifest_hash,
    ManifestContract, ManifestError,
};
pub use supervisor::{now_ms, EngineStats, SupervisorEngine};
