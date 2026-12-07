//! Privileged fixed-policy Jenkins execution host. Candidate data selects identity,
//! never a command, account, configuration pathname or installed helper.
mod admission;
mod artifacts;
pub mod boot;
mod cargo;
mod filesystem;
mod host;
pub mod host_env;
mod process;
mod release_inputs;
mod source;
mod stage;
mod supervision;

pub use admission::{ActionRequest, Config, Launcher};
pub use artifacts::{seal_portal_artifacts, ArtifactExport, ArtifactIdentity, ArtifactSealRequest};
pub use boot::assembly;
pub use boot::assembly::{register, HostFactory};
pub use cargo::{
    cache as cargo_cache, publication as cargo_publication, session as cargo_session,
};
pub(crate) use cargo::profile as cargo_profile;
pub use host::{public_main, VerificationHost};
pub use host_env::{HostEnv, HostEnvRequest, HostEnvResponse, NativeHostEnv, ResolvedAccounts};
pub(crate) use host_env::locks as host_locks;
pub use host_locks::{LockWait, RunLocks};
pub use process::{
    private_child_main, ExecutionRequest, ExecutionResult, NativeProcess, ProcessAuthority,
};
pub use release_inputs::capture_release_artifacts;
pub use stage::StageRequest;

#[cfg(test)]
#[path = "offline_verifier_tests.rs"]
mod offline_verifier_tests;
