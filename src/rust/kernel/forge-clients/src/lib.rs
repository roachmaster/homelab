//! Unified `IoClient` facade crate for Forge with boot-time core selection.

#[cfg(feature = "cloudflare-access")]
pub mod access;
#[cfg(feature = "apt")]
pub mod apt;
pub mod boot;
#[cfg(feature = "cargo")]
pub mod cargo;
#[cfg(feature = "disk")]
pub mod disk;
#[cfg(feature = "fifo")]
pub mod fifo;
#[cfg(feature = "fs")]
pub mod fs;
#[cfg(feature = "gh")]
pub mod gh;
#[cfg(feature = "git")]
pub mod git;
#[cfg(feature = "gpg")]
pub mod gpg;
#[cfg(feature = "ip")]
pub mod ip;
#[cfg(feature = "jetstream")]
pub mod jetstream;
#[cfg(feature = "kill")]
pub mod kill;
#[cfg(feature = "make")]
pub mod make;
#[cfg(feature = "node")]
pub mod node;
#[cfg(feature = "nodejs")]
pub mod nodejs;
#[cfg(feature = "pg")]
pub mod pg;
#[cfg(feature = "process")]
pub mod process;
#[cfg(feature = "procps")]
pub mod procps;
#[cfg(feature = "python")]
pub mod python;
#[cfg(feature = "rclone")]
pub mod rclone;
#[cfg(feature = "rustc")]
pub mod rustc;
pub mod spy;
#[cfg(feature = "ss")]
pub mod ss;
#[cfg(feature = "ssh")]
pub mod ssh;
#[cfg(feature = "systemd")]
pub mod systemd;
#[cfg(feature = "process")]
pub mod tool;
#[cfg(feature = "trunk")]
pub mod trunk;
#[cfg(feature = "uname")]
pub mod uname;

pub use boot::{register, Clients, FacadeConfig, FacadeError, FacadeFactory, FacadeProvider};
pub use spy::{SpyEntry, SpyIoClient, SpyRecorder};
#[cfg(feature = "process")]
pub use tool::BoundedText;

forge_macros::render_template!(
    "kernel/forge-clients/resources/boot_facade.yaml",
    "kernel/forge-clients/templates/lib_exports.tmpl",
    "kernel/forge-clients/resources/boot_facade.schema.yaml",
);
