//! Native execution and test-owned scripted execution.

mod connection;
mod native;
#[cfg(test)]
mod scripted;
#[cfg(test)]
mod tests;

pub(crate) use connection::open;
pub(crate) use native::NativeCrudClient;
#[cfg(test)]
pub(crate) use scripted::ScriptedCrudClient;
