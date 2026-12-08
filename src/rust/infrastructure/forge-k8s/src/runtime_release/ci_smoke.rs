//! Run and record the isolated CI planner smoke for a verified main artifact.

mod issued_job;
mod provenance;
mod workflow;

use issued_job::IssuedJob;
pub(super) use provenance::require_peer_role;
pub(crate) use workflow::run;
use workflow::{
    allocate_namespace, canonical_action_id, check_plan, checked, cleanup, install, observe,
    ready_pod, BuildAttestation,
};
pub(super) use workflow::{
    require_main_verification, require_planner_attestation, MainVerification,
};
pub use workflow::{VerifiedSmoke, VerifyInput};

#[cfg(test)]
#[path = "tests/ci_smoke.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/ci_smoke_offline_tests.rs"]
mod offline_tests;
