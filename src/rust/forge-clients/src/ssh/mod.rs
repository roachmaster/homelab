//! Bounded `ssh` and `scp` client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `ssh` client is enabled in `FacadeConfig`.
pub const SSH_BINDING: &str = "forge.clients.ssh";
/// Registry group identifier for standalone `ssh::register`.
pub const SSH_GROUP_ID: &str = "forge.clients.ssh";

#[cfg(any(test, feature = "test-doubles"))]
pub use modules::boot::{memory_ssh, MemorySshClient};
pub use modules::boot::{register, register_with, spy_ssh, SshFactory, SshSpyClient};
pub use modules::client::{
    ScpCopyFromOptions, ScpCopyToOptions, ScpRemote, SshClient, SshExecOptions,
    SshKeygenLookupOptions, SshPolicy, SshTransportOptions, StrictHostKeyChecking,
    DEFAULT_SCP_PROGRAM, DEFAULT_SSH_KEYGEN_PROGRAM, DEFAULT_SSH_PROGRAM,
};
pub use modules::ops::{BoxedSshClient, SshOps};
