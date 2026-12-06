//! Per-environment containers: stage, freeze, then construct.

mod container;

pub use container::{Assemble, EnvBuilder, FrozenEnv};

#[cfg(test)]
mod tests;
