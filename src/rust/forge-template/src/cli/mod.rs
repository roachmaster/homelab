//! Opt-in single-shot terminal adapter. Rendering/public assembly do not require
//! this feature. No JSON fallback, shell execution, output-file writing or plugins.

mod application;
mod catalog;
mod error;
mod input;
mod io;
mod runner;
mod task;

#[cfg(test)]
mod tests;

pub use runner::run;
