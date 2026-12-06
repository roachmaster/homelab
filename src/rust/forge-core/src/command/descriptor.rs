//! Command descriptor trait and static declaration types.

use std::fmt;

/// Describes one or more exposed operations without invoking them.
///
/// Implementations must return static descriptor values without effects: no task
/// execution, client calls, resource acquisition or discovery through live I/O.
/// This is a behavioral contract, not a compiler-enforced purity guarantee;
/// implementations are trusted Rust code and their panics propagate.
///
/// A single operation returns a one-element slice. A capability-owned input enum
/// multiplexing several operations returns one descriptor per exposed operation,
/// each with its own arguments. No framework-global business enum is required.
/// Composition selects the descriptions belonging to registered bindings; merely
/// implementing this trait does not register, authorize or execute anything.
///
/// The descriptions are explicit declarations, not reflection of a Rust input
/// type. Consumers must verify their agreement with typed inputs and adapters.
/// Use [`crate::command::validate_descriptors`] to check a complete returned set
/// before exposing it; calling this method does not perform validation
/// automatically.
///
/// ```
/// use forge_core::command::{
///     validate_descriptors, ArgumentDescriptor, CommandDescriptor, DataType,
///     DescribeCommand, Presence,
/// };
///
/// struct Catalog; // No execution trait is required.
///
/// impl DescribeCommand for Catalog {
///     fn descriptors(&self) -> &'static [CommandDescriptor] {
///         &[CommandDescriptor {
///             name: "files.inspect",
///             help: "Inspect a file without changing it.",
///             arguments: &[ArgumentDescriptor {
///                 name: "path",
///                 help: "The file to inspect.",
///                 data_type: DataType::Path,
///                 presence: Presence::Required,
///             }],
///         }]
///     }
/// }
///
/// let catalog: &dyn DescribeCommand = &Catalog;
/// assert_eq!(catalog.descriptors()[0].arguments[0].data_type, DataType::Path);
/// validate_descriptors(catalog.descriptors()).unwrap();
/// ```
pub trait DescribeCommand {
    fn descriptors(&self) -> &'static [CommandDescriptor];
}

/// Presentation metadata for one exposed operation, not an executable binding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommandDescriptor {
    /// Stable operation name, with protocol-specific spelling left to adapters.
    pub name: &'static str,
    /// Human-readable explanation of what the operation does.
    pub help: &'static str,
    /// Business arguments in presentation order; an empty slice is valid.
    pub arguments: &'static [ArgumentDescriptor],
}

/// A named business input, independent of positional/flag/wire representation.
///
/// A CLI's `--help` or `-h` definition belongs to that adapter, not to every
/// business input. Its help argument can use this same metadata type separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArgumentDescriptor {
    pub name: &'static str,
    pub help: &'static str,
    pub data_type: DataType,
    pub presence: Presence,
}

/// Semantic input categories, not Rust reflection, codecs or schema validators.
///
/// `Path` does not require UTF-8 and does not promise existence or permissions.
/// `Custom` names a capability-owned concept without registering a runtime type.
/// An adapter owns its accepted textual/wire representation and conversions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataType {
    Bool,
    Text,
    Path,
    I64,
    U64,
    F64,
    Custom(&'static str),
}

impl fmt::Display for DataType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Bool => "bool",
            Self::Text => "text",
            Self::Path => "path",
            Self::I64 => "i64",
            Self::U64 => "u64",
            Self::F64 => "f64",
            Self::Custom(name) => name,
        })
    }
}

/// Whether a caller must supply an argument.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Presence {
    Required,
    Optional {
        /// Human-readable default only: not parsed, applied or type-checked.
        /// `None` means no default is advertised; an empty text default is valid.
        default: Option<&'static str>,
    },
}
