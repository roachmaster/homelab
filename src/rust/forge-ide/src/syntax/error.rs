use super::model::{SourceSpan, MAX_DECLARATION_DEPTH};
use std::{error::Error, fmt};

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "yaml", derive(serde::Serialize))]
#[cfg_attr(feature = "yaml", serde(tag = "kind", rename_all = "snake_case"))]
pub enum SyntaxError {
    InvalidLimits { max_nodes: usize, max_depth: usize },
    Parse { message: String, span: SourceSpan },
    TokenLimit { limit: usize, span: SourceSpan },
    TokenDepthLimit { limit: usize, span: SourceSpan },
    NodeLimit { limit: usize, span: SourceSpan },
    DepthLimit { limit: usize, span: SourceSpan },
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits { .. } => write!(
                formatter,
                "syntax outline requires positive node/depth budgets and depth at most {MAX_DECLARATION_DEPTH}"
            ),
            Self::Parse { message, span } => write!(
                formatter,
                "Rust syntax at {}:{}: {message}",
                span.start.line, span.start.column
            ),
            Self::TokenLimit { limit, span } => write!(
                formatter,
                "Rust token limit {limit} exceeded at {}:{}",
                span.start.line, span.start.column
            ),
            Self::TokenDepthLimit { limit, span } => write!(
                formatter,
                "Rust token-group depth limit {limit} exceeded at {}:{}",
                span.start.line, span.start.column
            ),
            Self::NodeLimit { limit, span } => write!(
                formatter,
                "Rust declaration node limit {limit} exceeded at {}:{}",
                span.start.line, span.start.column
            ),
            Self::DepthLimit { limit, span } => write!(
                formatter,
                "Rust declaration depth limit {limit} exceeded at {}:{}",
                span.start.line, span.start.column
            ),
        }
    }
}

impl Error for SyntaxError {}
