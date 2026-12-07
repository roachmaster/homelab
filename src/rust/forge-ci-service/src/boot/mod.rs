//! Effect-free boot registrar and two-stage factory runtime for `forge-ci-service`.

pub mod config;
mod registration;

#[cfg(test)]
mod tests;

pub use registration::{
    register, BootError, CiServiceFactory, CiServiceRecipe, RunningCiService, GROUP_ID,
    SERVICE_BINDING,
};
