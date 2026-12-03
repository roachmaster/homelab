//! Standard `boot` module for `forge-ide-web-host`.
//!
//! Exports `GROUP_ID` and `*_BINDING` constants, pure `Config`, typed
//! `BootError`, `IoClient` contracts for relays/inspection/assets, effect-free
//! `register` / `register_with`, host `assemble`, and `boot::memory` doubles.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    assemble, register, register_host_legacy, register_with, AssetReadRequest, AssetReadResponse,
    AssetsRootFactory, BootError, Config, Factories, GenericFactories, InjectedFactory,
    InspectionIoClient, InspectionRequest, InspectionResponse, RelayKind, RelayRequest,
    RelayResponse, ServiceHostFactory, ASSETS_BINDING, GROUP_ID, RELAYS_BINDING,
    REMOTE_HTTPS_BINDING, SERVICE_BINDING, WEB_ASSETS_BINDING,
};
