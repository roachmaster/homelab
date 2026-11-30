//! Bounded `systemctl` / `journalctl` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `systemd` client is enabled in `FacadeConfig`.
pub const SYSTEMD_BINDING: &str = "forge.clients.systemd";
/// Registry group identifier for standalone `systemd::register`.
pub const SYSTEMD_GROUP_ID: &str = "forge.clients.systemd";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_systemd, MemorySystemdClient};
pub use modules::boot::{register, register_with, spy_systemd, SystemdFactory, SystemdSpyClient};
pub use modules::client::{
    JournalctlOptions, SystemctlOptions, SystemdClient, SystemdPolicy, SystemdScope,
    DEFAULT_JOURNALCTL_PROGRAM, DEFAULT_SYSTEMCTL_PROGRAM,
};
pub use modules::ops::{BoxedSystemdClient, SystemdOps};
