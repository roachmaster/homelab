//! Installed workspace supervisor, isolated from both checkout Pods and the agent process.
mod admission;
mod api;
mod cluster;
mod service;
pub use service::{check_admission, run};

#[cfg(test)]
pub(crate) mod tests;
