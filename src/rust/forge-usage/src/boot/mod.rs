//! Standard `boot` module for `forge-usage`.
//!
//! Owns `STORE_BINDING` (`forge.usage.store`), exposes `COLLECTOR_BINDING`,
//! `PROVIDER_BINDING`, and `RPC_BINDING`, validates pure startup `Config`,
//! wraps usage filesystem/store/RPC/provider boundaries behind `IoClient` ports
//! and 2-stage recipes, and exports in-memory doubles under `boot::memory`.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    register, register_with, BootError, CollectorFactory, CollectorHandle, CollectorRecipe, Config,
    Factories, GenericFactories, InjectedFactory, SystemUsageFs, UsageFsFactory, UsageFsRequest,
    UsageFsResponse, UsageRpcRequest, UsageRpcResponse, UsageStoreRequest, UsageStoreResponse,
    COLLECTOR_BINDING, GROUP_ID, PROVIDER_BINDING, RPC_BINDING, STORE_BINDING,
};
