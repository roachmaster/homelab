//! Explicit agent/client application composition. Remote capability contracts
//! live in their optional libraries, not in this application package.
mod boot;
mod cli;
mod dispatch;
mod error;
mod host;

pub(crate) use boot::config;
pub use cli::run;
pub(crate) use error::assembly;
pub use error::AppError;
