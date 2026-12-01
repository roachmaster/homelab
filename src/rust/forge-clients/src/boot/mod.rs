//! Composition-root bootstrap registration and [`FacadeProvider`] for `forge-clients`.

mod modules;

#[cfg(feature = "disk")]
pub use modules::config::DiskCoreMode;
#[cfg(feature = "fs")]
pub use modules::config::FsCoreMode;
#[cfg(feature = "node")]
pub use modules::config::NodeCoreMode;
#[cfg(feature = "process")]
pub use modules::config::ProcessCoreMode;
#[cfg(feature = "process-streaming")]
pub use modules::config::ProcessSessionCoreMode;
pub use modules::config::{CoreMode, FacadeConfig, FacadeError, SpyInner};
pub use modules::provider::{
    register, Clients, FacadeFactory, FacadeProvider, FACADE_BINDING, GROUP_ID,
};

forge_macros::render_template!(
    "forge-clients/resources/boot_facade.yaml",
    "forge-clients/templates/boot_exports.tmpl",
    "forge-clients/resources/boot_facade.schema.yaml",
);
