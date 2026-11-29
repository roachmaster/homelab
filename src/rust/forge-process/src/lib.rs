//! Compatibility shim re-exporting `forge_clients::{process, git}`.

pub use forge_clients::git;
pub use forge_clients::git::{GitClient, GitError, GitPolicy};
pub use forge_clients::process::{
    boot, register, register_with, system, types, BootError, BoundedProcessFactory, Config,
    EnvPolicy, ExitStatus, Factories, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy,
    StdioPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy, UnixCredentials,
    BOUNDED_BINDING, GROUP_ID,
};
