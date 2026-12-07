//! Terminal-owned file configuration and presentation for the selected Jenkins port.

#[cfg(feature = "terminal-jenkins")]
mod client;
mod codec;

#[cfg(test)]
mod tests;

#[cfg(feature = "terminal-jenkins")]
pub(crate) use client::configured;
pub(crate) use codec::{decode, format_output, is_jenkins};
