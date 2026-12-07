//! Loopback Rust verifier microservice (`forge-ci-service`) replacing Jenkins
//! queueing, monotonic run numbers, supervised execution around
//! `forge-native-ci-check`, and read-only build history.

pub mod boot;
pub mod http;
mod log_retention;
mod pipeline;
mod publisher;
mod queue;
pub mod supervisor;

pub use boot::config;
pub use pipeline::manifest;
pub use publisher::bridge;
pub use queue::ledger;
pub use boot::{
    register, BootError, CiServiceFactory, CiServiceRecipe, RunningCiService, GROUP_ID,
    SERVICE_BINDING,
};
pub use bridge::{
    build_bridge, CiServiceError, CiServiceKind, CiServicePayload, CiServiceResponse,
    HistoryQueryArgs, ResultLookupArgs, RunLookupArgs, ShadowCompareArgs, SubmitArgs,
    TokenAdmission, VerifiedCallerContext, VerifierBridge, CONTRACT_VERSION, ROUTE_CANCEL,
    ROUTE_HISTORY, ROUTE_RESULT, ROUTE_SHADOW_COMPARE, ROUTE_STATUS, ROUTE_SUBMIT,
};
pub use config::{load_config_file, ConfigError, ServiceConfig};
pub use http::{bind_loopback, serve, token_fingerprint};
pub use ledger::{
    compare_with_jenkins, DurableLedger, EnqueueRequest, JenkinsShadowVerdict, LedgerError,
    RunRecord, RunStatus, ShadowComparison, Verdict, LEDGER_VERSION,
};
pub use manifest::{
    build_manifest_contract, canonical_json_bytes, sha256_hex, validate_manifest_hash,
    ManifestContract, ManifestError,
};
pub use supervisor::{now_ms, EngineStats, SupervisorEngine};
