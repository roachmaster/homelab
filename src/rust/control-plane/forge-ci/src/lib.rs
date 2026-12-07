//! CI service and fixed-policy verifier used by the native release pipeline.

pub mod boot;
pub mod service;
pub mod verifier;

pub use service as forge_ci_service;
pub use verifier as forge_ci_verifier;
