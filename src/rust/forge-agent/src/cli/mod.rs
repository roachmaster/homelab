//! Thin bounded argument/output adapters. Config and response JSON never become
//! untyped application payloads. Help invokes no factory, network or project read.

mod adapter;

pub(crate) use adapter::help_text;
pub use adapter::run;

#[cfg(test)]
mod tests;
