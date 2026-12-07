//! Hardened git client facade over [`crate::process`].

mod client;
mod ops;
#[cfg(test)]
mod tests;

pub use client::{
    GitClient, GitError, GitPolicy, DEFAULT_GIT_GRACE_SECS, DEFAULT_GIT_KILL_WAIT_SECS,
    DEFAULT_GIT_MAX_STDERR, DEFAULT_GIT_MAX_STDOUT, DEFAULT_GIT_PATH, DEFAULT_GIT_PROGRAM,
    DEFAULT_GIT_TIMEOUT_SECS, GIT_BINDING, MAX_WORKSPACE_BUNDLE_BYTES,
};
pub use ops::{BoxedGitClient, GitOps, GitRepo};
