//! Hardened git client facade over [`crate::process`].

mod modules;

/// Binding identifier published when the `git` client is enabled in `FacadeConfig`.
pub const GIT_BINDING: &str = "forge.clients.git";

pub use modules::client::{
    GitClient, GitError, GitPolicy, DEFAULT_GIT_GRACE_SECS, DEFAULT_GIT_KILL_WAIT_SECS,
    DEFAULT_GIT_MAX_STDERR, DEFAULT_GIT_MAX_STDOUT, DEFAULT_GIT_PATH, DEFAULT_GIT_PROGRAM,
    DEFAULT_GIT_TIMEOUT_SECS, MAX_WORKSPACE_BUNDLE_BYTES,
};
pub use modules::ops::{BoxedGitClient, GitOps, GitRepo};
