//! Run and record the isolated CI planner smoke for a verified main artifact.

mod issued_job;
mod provenance;
mod workflow;

pub use workflow::{VerifiedSmoke, VerifyInput};
pub(super) use workflow::{
    MainVerification, require_main_verification, require_planner_attestation,
};
pub(crate) use workflow::run;
use issued_job::IssuedJob;
use workflow::{
    allocate_namespace, canonical_action_id, check_plan, checked, cleanup, install, observe,
    ready_pod, BuildAttestation,
};

#[cfg(test)]
#[path = "tests/ci_smoke.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/ci_smoke_offline_tests.rs"]
mod offline_tests;
