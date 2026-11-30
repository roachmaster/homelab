//! Composition-root bootstrap registration and [`FacadeProvider`] for `forge-clients`.

mod modules;

#[cfg(feature = "cargo")]
pub use crate::cargo::CARGO_BINDING;
#[cfg(feature = "disk")]
pub use crate::disk::DISK_BINDING;
#[cfg(feature = "fifo")]
pub use crate::fifo::FIFO_BINDING;
#[cfg(feature = "git")]
pub use crate::git::GIT_BINDING;
#[cfg(feature = "ip")]
pub use crate::ip::IP_BINDING;
#[cfg(feature = "kill")]
pub use crate::kill::KILL_BINDING;
#[cfg(feature = "make")]
pub use crate::make::MAKE_BINDING;
#[cfg(feature = "node")]
pub use crate::node::NODE_BINDING;
#[cfg(feature = "nodejs")]
pub use crate::nodejs::NODEJS_BINDING;
#[cfg(feature = "pg")]
pub use crate::pg::PG_BINDING;
#[cfg(feature = "process")]
pub use crate::process::PROCESS_BINDING;
#[cfg(feature = "python")]
pub use crate::python::PYTHON_BINDING;
#[cfg(feature = "rclone")]
pub use crate::rclone::RCLONE_BINDING;
#[cfg(feature = "rustc")]
pub use crate::rustc::RUSTC_BINDING;
#[cfg(feature = "ssh")]
pub use crate::ssh::SSH_BINDING;
#[cfg(feature = "systemd")]
pub use crate::systemd::SYSTEMD_BINDING;
#[cfg(feature = "trunk")]
pub use crate::trunk::TRUNK_BINDING;

#[cfg(feature = "cargo")]
pub use modules::config::CargoConfig;
#[cfg(feature = "disk")]
pub use modules::config::DiskCoreMode;
#[cfg(feature = "fifo")]
pub use modules::config::FifoConfig;
#[cfg(feature = "git")]
pub use modules::config::GitConfig;
#[cfg(feature = "ip")]
pub use modules::config::IpConfig;
#[cfg(feature = "kill")]
pub use modules::config::KillConfig;
#[cfg(feature = "make")]
pub use modules::config::MakeConfig;
#[cfg(feature = "node")]
pub use modules::config::NodeCoreMode;
#[cfg(feature = "nodejs")]
pub use modules::config::NodeJsConfig;
#[cfg(feature = "pg")]
pub use modules::config::PgConfig;
#[cfg(feature = "process")]
pub use modules::config::ProcessCoreMode;
#[cfg(feature = "python")]
pub use modules::config::PythonConfig;
#[cfg(feature = "rclone")]
pub use modules::config::RcloneConfig;
#[cfg(feature = "rustc")]
pub use modules::config::RustcConfig;
#[cfg(feature = "ssh")]
pub use modules::config::SshConfig;
#[cfg(feature = "systemd")]
pub use modules::config::SystemdConfig;
#[cfg(feature = "trunk")]
pub use modules::config::TrunkConfig;
pub use modules::config::{CoreMode, FacadeConfig, FacadeError, SpyInner};
pub use modules::provider::{
    register, Clients, FacadeFactory, FacadeProvider, FACADE_BINDING, GROUP_ID,
};
