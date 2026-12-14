//! Daemon composition after the client and service registrations are frozen.

mod assembly;
#[cfg(test)]
mod tests;

pub use assembly::create;
