//! Shared, dependency-light data structures for the game runtime.

mod ring;
#[cfg(test)]
mod tests;

pub(crate) use ring::Ring;
