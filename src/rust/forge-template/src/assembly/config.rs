//! Startup render configuration and owned template source variants.

use crate::{Limits, Schema};

/// Explicit startup source, schema and budgets. Neither variant reads files or
/// environment variables. Use `include_str!` at the consumer boundary for a
/// compiled-in template; runtime source loading is the consumer's responsibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderConfig {
    Embedded {
        source: &'static str,
        schema: Schema,
        limits: Limits,
    },
    Inline {
        source: String,
        schema: Schema,
        limits: Limits,
    },
}

pub(super) enum Source {
    Embedded(&'static str),
    Inline(String),
}
impl Source {
    pub(super) fn text(&self) -> &str {
        match self {
            Self::Embedded(source) => source,
            Self::Inline(source) => source,
        }
    }
}
