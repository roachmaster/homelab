//! Terminal-owned file configuration and presentation for the selected Jenkins port.

mod client;
mod codec;

#[cfg(test)]
mod tests;

pub(crate) use client::{ConfiguredClient, configured};
pub(crate) use codec::{decode, format_output, is_jenkins};
