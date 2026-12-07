//! Public startup facade for the stateless hello service.

pub mod config;
mod registration;
mod run;

pub use registration::{assemble, register, HelloServerFactory, GROUP_ID, SERVER_BINDING};
pub use run::run;

#[cfg(test)]
mod tests;
