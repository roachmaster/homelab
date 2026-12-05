//! Installed workspace supervisor, isolated from both checkout Pods and the agent process.
mod api;
mod cluster;
mod service;
pub use service::run;

#[cfg(test)]
mod tests;
