//! Shared, dependency-light validation for template identifiers and method names.

mod identifier;

#[cfg(test)]
mod tests;

pub(crate) use identifier::{identifier, method_name};
