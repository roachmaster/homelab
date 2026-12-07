//! Standard `boot` module for `forge-ide-web-host`.
//!
//! Exports `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` contracts for relays/inspection/assets, effect-free
//! `register` / `register_with`, host `assemble`, legacy compatibility shims,
//! and `boot::memory` doubles.

mod compatibility;
pub(crate) mod config;
mod error;
#[cfg(any(test, feature = "test-doubles"))]
pub mod memory;
mod registration;
#[cfg(test)]
mod tests;

pub use compatibility::{register_host, register_host_legacy};
pub use config::{load_config, Config, HostConfig, HostLimits, NodeConfig, SessionAuth};
pub use error::{BootError, HostError};
pub use registration::{
    assemble, register, register_with, AssetReadRequest, AssetReadResponse, AssetsRootFactory,
    Factories, GenericFactories, InjectedFactory, InspectionIoClient, InspectionRequest,
    InspectionResponse, RelayKind, RelayRequest, RelayResponse, ServiceHostFactory,
    ASSETS_BINDING, GROUP_ID, RELAYS_BINDING, REMOTE_HTTPS_BINDING, SERVICE_BINDING,
    WEB_ASSETS_BINDING,
};
