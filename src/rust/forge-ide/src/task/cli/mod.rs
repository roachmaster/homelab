//! Thin command-line boundary and explicit single-shot application composition.

mod bridge;
mod parse;
mod run;
#[cfg(test)]
mod tests;

pub use bridge::Catalog;
pub use run::run;
