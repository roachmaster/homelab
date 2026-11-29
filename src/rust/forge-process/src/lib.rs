//! Universal bounded process-execution `IoClient` capability for Forge.

pub mod boot;
pub mod git;
pub mod system;
pub mod types;

pub use boot::{
    register, register_with, BootError, BoundedProcessFactory, Config, Factories, BOUNDED_BINDING,
    GROUP_ID,
};
pub use git::{GitClient, GitError, GitPolicy};
pub use system::SystemProcessClient;
pub use types::{
    EnvPolicy, ExitStatus, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    TeardownPolicy, TimeoutPolicy, UnixCredentials,
};
