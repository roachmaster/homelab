//! Standard `boot` module for `forge-clients::process`.
//!
//! Exposes fixed `GROUP_ID` and `BOUNDED_BINDING` constants, pure `Config`,
//! typed `BootError`, repeatable `BoundedProcessFactory`, `Factories`,
//! effect-free `register` / `register_with`, and in-memory doubles under
//! `boot::memory`.

#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;
mod registration;

pub use registration::{
    register, register_with, BootError, BoundedProcessFactory, Config, Factories, BOUNDED_BINDING,
    GROUP_ID,
};
