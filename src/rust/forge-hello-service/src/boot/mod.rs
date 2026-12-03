//! Public startup facade for the stateless hello service.

mod registration;

pub use registration::{assemble, register, HelloServerFactory, GROUP_ID, SERVER_BINDING};
