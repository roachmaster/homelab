//! Effect-free boot registrar and two-stage factory runtime for `forge-ci-service`.

mod registration;

pub use registration::{
    register, BootError, CiServiceFactory, CiServiceRecipe, RunningCiService, GROUP_ID,
    SERVICE_BINDING,
};
