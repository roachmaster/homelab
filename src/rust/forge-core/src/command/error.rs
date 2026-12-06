//! Validation error type for command descriptors.

use std::fmt;

/// Invalid descriptor declarations, with the affected names or argument index.
///
/// Blank means empty or entirely Unicode whitespace. Name identity is exact and
/// case-sensitive; validation does not trim, normalize or impose a CLI grammar.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DescriptorError {
    EmptyDescriptorSet,
    EmptyCommandName,
    EmptyCommandHelp {
        command: &'static str,
    },
    DuplicateCommandName {
        command: &'static str,
    },
    EmptyArgumentName {
        command: &'static str,
        index: usize,
    },
    EmptyArgumentHelp {
        command: &'static str,
        argument: &'static str,
    },
    EmptyCustomDataType {
        command: &'static str,
        argument: &'static str,
    },
    DuplicateArgumentName {
        command: &'static str,
        argument: &'static str,
    },
}

impl fmt::Display for DescriptorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyDescriptorSet => formatter.write_str("command descriptor set is empty"),
            Self::EmptyCommandName => formatter.write_str("command name is blank"),
            Self::EmptyCommandHelp { command } => {
                write!(formatter, "command {command:?} help is blank")
            }
            Self::DuplicateCommandName { command } => {
                write!(formatter, "duplicate command name {command:?}")
            }
            Self::EmptyArgumentName { command, index } => {
                write!(
                    formatter,
                    "command {command:?} argument {index} name is blank"
                )
            }
            Self::EmptyArgumentHelp { command, argument } => {
                write!(
                    formatter,
                    "command {command:?} argument {argument:?} help is blank"
                )
            }
            Self::EmptyCustomDataType { command, argument } => {
                write!(
                    formatter,
                    "command {command:?} argument {argument:?} custom type name is blank"
                )
            }
            Self::DuplicateArgumentName { command, argument } => {
                write!(
                    formatter,
                    "command {command:?} has duplicate argument name {argument:?}"
                )
            }
        }
    }
}

impl std::error::Error for DescriptorError {}
