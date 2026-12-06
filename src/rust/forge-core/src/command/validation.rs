//! Assembly-time validation for static command descriptor sets.

use super::descriptor::{CommandDescriptor, DataType};
use super::error::DescriptorError;

impl CommandDescriptor {
    /// Checks nonblank names/help/custom-type labels and unique argument names.
    ///
    /// Reports the first invalid declaration in presentation order. No input is
    /// parsed, default applied, runtime type reflected or operation executed.
    /// This does not establish agreement with a typed input, route or adapter.
    pub fn validate(&self) -> Result<(), DescriptorError> {
        if self.name.trim().is_empty() {
            return Err(DescriptorError::EmptyCommandName);
        }
        if self.help.trim().is_empty() {
            return Err(DescriptorError::EmptyCommandHelp { command: self.name });
        }
        for (index, argument) in self.arguments.iter().enumerate() {
            if argument.name.trim().is_empty() {
                return Err(DescriptorError::EmptyArgumentName {
                    command: self.name,
                    index,
                });
            }
            if argument.help.trim().is_empty() {
                return Err(DescriptorError::EmptyArgumentHelp {
                    command: self.name,
                    argument: argument.name,
                });
            }
            if matches!(argument.data_type, DataType::Custom(name) if name.trim().is_empty()) {
                return Err(DescriptorError::EmptyCustomDataType {
                    command: self.name,
                    argument: argument.name,
                });
            }
            if self.arguments[..index]
                .iter()
                .any(|previous| previous.name == argument.name)
            {
                return Err(DescriptorError::DuplicateArgumentName {
                    command: self.name,
                    argument: argument.name,
                });
            }
        }
        Ok(())
    }
}

/// Validates a nonempty operation set and rejects duplicate operation names.
///
/// Each operation is checked with [`CommandDescriptor::validate`], then compared
/// with earlier operation names. The first error in slice order is returned.
/// Argument names may repeat across different operations. This is a declaration
/// check, not a route registry, authorization policy or complete input schema.
/// Validation is allocation-free and quadratic in operation/argument counts,
/// intended for small static catalogs at assembly time, not per-request parsing.
pub fn validate_descriptors(descriptors: &[CommandDescriptor]) -> Result<(), DescriptorError> {
    if descriptors.is_empty() {
        return Err(DescriptorError::EmptyDescriptorSet);
    }
    for (index, descriptor) in descriptors.iter().enumerate() {
        descriptor.validate()?;
        if descriptors[..index]
            .iter()
            .any(|previous| previous.name == descriptor.name)
        {
            return Err(DescriptorError::DuplicateCommandName {
                command: descriptor.name,
            });
        }
    }
    Ok(())
}
