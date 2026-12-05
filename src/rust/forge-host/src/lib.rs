//! Forge host composition: the production process roots live in
//! this crate's binaries because they depend on forge-postgres
//! (which itself depends on the worker/publication crates), so they
//! cannot live inside the crates they compose.

pub mod boot;
pub mod gpu_proxy;
pub mod runner_http;
pub mod workspace_subscription;
pub mod workspace_wake;

mod runner_inference;
pub mod workspace_supervisor;
