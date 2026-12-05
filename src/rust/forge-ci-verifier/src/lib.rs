//! Privileged fixed-policy Jenkins execution host. Candidate data selects identity,
//! never a command, account, configuration pathname or installed helper.
mod admission;
mod artifacts;
mod assembly;
pub mod boot;
pub mod cargo_cache;
mod cargo_profile;
pub mod cargo_publication;
pub mod cargo_session;
mod child;
mod filesystem;
mod host;
pub mod host_env;
mod host_locks;
mod process;
mod release_inputs;
mod source;
mod stage;
mod supervision;

pub use admission::{ActionRequest, Config, Launcher};
pub use artifacts::{seal_portal_artifacts, ArtifactExport, ArtifactIdentity, ArtifactSealRequest};
pub use assembly::{register, HostFactory};
pub use child::private_child_main;
pub use host::{public_main, VerificationHost};
pub use host_env::{HostEnv, HostEnvRequest, HostEnvResponse, NativeHostEnv, ResolvedAccounts};
pub use host_locks::{LockWait, RunLocks};
pub use process::{ExecutionRequest, ExecutionResult, NativeProcess, ProcessAuthority};
pub use release_inputs::capture_release_artifacts;
pub use stage::StageRequest;

#[cfg(test)]
#[path = "offline_verifier_tests.rs"]
mod offline_verifier_tests;
