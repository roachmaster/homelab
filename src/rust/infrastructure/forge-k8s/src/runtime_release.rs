//! Verified runtime release staging, CI smoke, distribution, and promotion.

mod activation;
mod admission;
pub mod ci_smoke;
pub mod distribution;
pub mod orchestrator;
pub mod promotion;

pub(crate) use admission::{approved_smoke_digest, stage, SMOKE_RESULTS_ROOT};
use admission::{
    completed_build, require_current_main, require_smoke, revision, validate_artifact, verify,
    CompletedBuild, SMOKE_RECEIPT_LIMIT,
};
pub use admission::{Input, Report, RuntimeRole, StageInput};
