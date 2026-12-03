//! Standard `boot` module for `forge-services`.
//!
//! Exports `GROUP_ID` and `MANAGER_BINDING`, pure `Config`, typed `BootError`,
//! `ServiceRequest` / `ServiceResponse` `IoClient` port over `ServiceManager`,
//! repeatable `ManagerFactory`, effect-free `register` / `register_with`, and
//! `boot::memory` in-memory doubles.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_with, register_with_facade, BootError, Config, FacadeFactories, Factories,
    GenericFactories, InjectedFactory, ManagerFactory, ServiceRequest, ServiceResponse,
    SystemManagerClient, GROUP_ID, MANAGER_BINDING,
};
