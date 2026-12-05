//! Verified distribution of one immutable proxy and vendor CLI bundle.
mod manifest;
mod staging;
mod startup;
pub use staging::{AgentBundle, SelectedBundle};
pub use startup::{stage_for_pod, Mounts};
#[cfg(test)]
mod tests;
