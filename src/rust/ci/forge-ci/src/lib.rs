//! CI service, fixed-policy verifier, bundle staging, and shared CI contracts
//! used by the native release pipeline.

pub mod boot;
pub mod service;
pub mod verifier;

pub use forge_ci_common::{
    events, hmac, native_policy, pipeline_policy, release_inputs, strict_json, workspace_coverage,
};
pub use service as forge_ci_service;
pub use verifier as forge_ci_verifier;
