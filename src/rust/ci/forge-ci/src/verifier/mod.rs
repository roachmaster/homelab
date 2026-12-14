//! Privileged fixed-policy Jenkins execution host. Candidate data selects identity,
//! never a command, account, configuration pathname or installed helper.
mod admission;
mod artifacts;
pub mod boot;
pub mod bundle;
mod cargo;
mod filesystem;
mod host;
pub mod order2;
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
pub(crate) use cargo::profile as cargo_profile;
pub use cargo::{cache as cargo_cache, publication as cargo_publication, session as cargo_session};
pub use host::{measure_checkout_coverage, public_main, VerificationHost};
pub(crate) use host_env::locks as host_locks;
pub use host_env::{HostEnv, HostEnvRequest, HostEnvResponse, NativeHostEnv, ResolvedAccounts};
pub use host_locks::{LockWait, RunLocks};
pub use process::{
    private_child_main, ExecutionRequest, ExecutionResult, NativeProcess, ProcessAuthority,
};
pub use release_inputs::{capture_for_policy, capture_release_artifacts};
pub use stage::{Stage1EvidenceDelivery, Stage1EvidenceRecorder, StageRequest};

#[cfg(test)]
pub(crate) use host::order2_fixture_receipt;
