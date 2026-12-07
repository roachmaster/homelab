//! Session runner and application-output presentation for one local invocation.

mod output;
mod run;

#[cfg(test)]
mod tests;

pub use output::format_output;
pub use run::run;
