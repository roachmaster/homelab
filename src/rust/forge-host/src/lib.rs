//! Forge host composition: the production process roots live in
//! this crate's binaries because they depend on forge-postgres
//! (which itself depends on the worker/publication crates), so they
//! cannot live inside the crates they compose.

pub mod boot;
pub mod gpu_proxy;

mod runner;
mod workspace;

pub use runner::http as runner_http;
pub(crate) use runner::inference as runner_inference;
pub use workspace::subscription as workspace_subscription;
pub use workspace::supervisor as workspace_supervisor;
pub use workspace::wake as workspace_wake;
