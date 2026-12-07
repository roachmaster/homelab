//! Composition root for agent startup. Typed configuration is loaded and
//! validated here; host assembly selects implementations from the resulting plan.

pub(crate) mod config;

#[cfg(test)]
mod tests;
