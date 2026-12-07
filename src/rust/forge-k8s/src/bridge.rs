//! Header-routed `Bridge`, typed `Payload`, and namespace/mutation `AdmissionPolicy`.

mod admission;
mod build;
mod contract;
mod runtime;

pub use admission::K8sAdmissionPolicy;
pub use build::{build_bridge, K8sBridge};
pub use contract::*;
