//! Static, transport-neutral descriptions of exposed command operations.
//!
//! Description is independent of execution: a task may opt into this contract,
//! while non-task command providers may implement it too. This module has no
//! task, I/O-client, ingress, parser, serialization or reflection dependency.

mod descriptor;
mod error;
#[cfg(test)]
mod tests;
mod validation;

pub use descriptor::{
    ArgumentDescriptor, CommandDescriptor, DataType, DescribeCommand, Presence,
};
pub use error::DescriptorError;
pub use validation::validate_descriptors;
