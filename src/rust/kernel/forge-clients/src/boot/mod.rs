//! Composition-root bootstrap registration and [`FacadeProvider`] for `forge-clients`.

mod config;
mod provider;
#[cfg(test)]
mod tests;

#[cfg(feature = "disk")]
pub use config::DiskCoreMode;
#[cfg(feature = "fs")]
pub use config::FsCoreMode;
#[cfg(feature = "node")]
pub use config::NodeCoreMode;
#[cfg(feature = "process")]
pub use config::ProcessCoreMode;
#[cfg(feature = "process-streaming")]
pub use config::ProcessSessionCoreMode;
pub use config::{CoreMode, FacadeConfig, FacadeError, SpyInner};
pub use provider::{
    register, Clients, FacadeFactory, FacadeProvider, FACADE_BINDING, GROUP_ID,
};

forge_macros::render_template!(
    "kernel/forge-clients/resources/boot_facade.yaml",
    "kernel/forge-clients/templates/boot_exports.tmpl",
    "kernel/forge-clients/resources/boot_facade.schema.yaml",
);
