use super::TemplateError;

/// Finite budgets, checked before parsing. Depth above 64 is rejected, not
/// clamped. Limits bound this library's traversal/output, not caller-owned
/// allocations, caller cloning/dropping of arbitrarily deep trees or wall time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_source_bytes: usize,
    pub max_depth: usize,
    /// Applies separately to syntax, schema and data nodes.
    pub max_nodes: usize,
    /// Applies separately to total schema-key and data-key/text bytes.
    pub max_data_bytes: usize,
    /// Combined schema-match, expression-preflight and render work, including lookup/iterations.
    pub max_steps: usize,
    pub max_output_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_source_bytes: 1_048_576,
            max_depth: 32,
            max_nodes: 10_000,
            max_data_bytes: 1_048_576,
            max_steps: 100_000,
            max_output_bytes: 1_048_576,
        }
    }
}
impl Limits {
    pub(crate) fn validate(self) -> Result<Self, TemplateError> {
        for (value, cap) in [
            (self.max_source_bytes, 16_777_216),
            (self.max_depth, 64),
            (self.max_nodes, 100_000),
            (self.max_data_bytes, 16_777_216),
            (self.max_steps, 1_000_000),
            (self.max_output_bytes, 16_777_216),
        ] {
            if value == 0 || value > cap {
                return Err(TemplateError::Configuration(
                    "limits must be positive and within documented caps",
                ));
            }
        }
        Ok(self)
    }
}
