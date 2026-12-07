//! Explicit agent/client application composition. Remote capability contracts
//! live in their optional libraries, not in this application package.
mod boot;
mod cli;
mod dispatch;
#[cfg(all(unix, feature = "driver"))]
pub mod driver;
mod error;

pub(crate) use boot::{config, host};
pub use cli::run;
pub(crate) use error::assembly;
pub use error::AppError;
