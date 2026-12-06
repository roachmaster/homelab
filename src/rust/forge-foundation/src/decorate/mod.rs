//! Decorators by composition: wrap what a factory creates.

mod decorator;

pub use decorator::{CallLog, Decorated, Decorator};

#[cfg(test)]
mod tests;
