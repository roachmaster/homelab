//! Synchronous IDE web-host service, inspection port, bridge dispatch, and managed edits.

mod dispatch;
mod edit_write;
mod factory;
mod host;
mod inspection;
mod state;

pub use factory::HostFactory;
pub use host::Host;
pub use inspection::InspectionPort;

pub(crate) use dispatch::{Command, Rejection};
