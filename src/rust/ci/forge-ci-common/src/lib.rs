//! Pure zero-I/O CI contracts shared across `forge-ci`, `forge-work`,
//! `forge-postgres`, `forge-host`, and `forge-k8s`.

pub mod events;
pub mod hmac;
pub mod native_policy;
pub mod order2;
pub mod pipeline_policy;
pub mod release_inputs;
pub mod stage1_evidence;
pub mod strict_json;
pub mod workspace_coverage;

pub use stage1_evidence::ActionRequest;
