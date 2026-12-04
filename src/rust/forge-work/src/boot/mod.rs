//! Standard `boot` module for `forge-work`.
//!
//! Owns the `forge.work.store` and `forge.work.external` binding constants,
//! stages `WorkCatalogFactory` and `WorkServiceRecipe` into a `PreparedGroup`,
//! separates `Bridge` route mounting (`mount_routes`) from startup staging,
//! and exposes in-memory doubles under `boot::memory`.

mod registration;

#[cfg(any(test, feature = "test-doubles"))]
pub use registration::memory;

pub use registration::{
    build_bridge, mount_routes, register, register_catalog, register_with, BootError, Config,
    Factories, GenericFactories, WorkCatalogFactory, WorkExternalRequest, WorkExternalResponse,
    WorkService, WorkServiceFactory, WorkServiceRecipe, WorkStoreRequest, WorkStoreResponse,
    CATALOG_BINDING, EXTERNAL_BINDING, GROUP_ID, SERVICE_BINDING, STORE_BINDING,
};
