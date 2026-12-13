//! Synchronous IDE web-host service, inspection port, report projection, bridge dispatch, and managed edits.

mod controller;
mod dispatch;
mod edit_write;
mod factory;
mod host;
mod inspection;
mod projection;
mod state;

#[cfg(test)]
mod component_tests;

pub use factory::HostFactory;
pub use host::Host;
pub use inspection::InspectionPort;
pub use projection::project_report;

pub(crate) use dispatch::{Command, Rejection};
