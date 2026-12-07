//! Explicit method registry, execution budget, and builtin method vocabulary.

mod budget;
mod builtins;
mod registry;

pub(crate) use budget::MethodBudget;
pub(crate) use registry::error;
pub use registry::MethodRegistry;
