//! Composed dyn-compatible [`GitOps`] trait and fluent [`GitRepo`] builder.

use super::client::{GitClient, GitError, GitPolicy};
use crate::process::{ProcessError, ProcessRequest, ProcessResponse, SharedProcessIo};
use forge_core::io_client::IoClient;
use std::path::Path;
use std::time::Duration;

/// Object-safe type alias for [`GitClient`] backed by a dynamically selected process core.
pub type BoxedGitClient = GitClient<SharedProcessIo>;

/// Dyn-compatible git facade exposed over a boot-selected process core.
pub trait GitOps: Send + Sync {
    /// Inspect the active [`GitPolicy`].
    fn policy(&self) -> &GitPolicy;

    /// Construct the exact [`ProcessRequest`] for one git invocation against `repo`.
    fn build_request(
        &self,
        repo: &Path,
        args: &[&str],
        timeout_override: Option<Duration>,
    ) -> ProcessRequest;

    /// Execute a git command with the policy's configured bounded timeout.
    fn run_bytes(&self, repo: &Path, args: &[&str]) -> Result<Vec<u8>, GitError>;

    /// Execute a git command with an explicit per-call bounded timeout override.
    fn run_bytes_with_timeout(
        &self,
        repo: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Result<Vec<u8>, GitError>;
}

impl dyn GitOps + '_ {
    /// Bind a repository path into a fluent [`GitRepo`] command builder.
    pub fn repo<'a>(&'a self, repo: &'a Path) -> GitRepo<'a> {
        GitRepo::new(self, repo)
    }
}

impl<P> GitOps for GitClient<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + Send
        + Sync,
{
    fn policy(&self) -> &GitPolicy {
        self.policy()
    }

    fn build_request(
        &self,
        repo: &Path,
        args: &[&str],
        timeout_override: Option<Duration>,
    ) -> ProcessRequest {
        self.build_request(repo, args, timeout_override)
    }

    fn run_bytes(&self, repo: &Path, args: &[&str]) -> Result<Vec<u8>, GitError> {
        self.run_bytes(repo, args)
    }

    fn run_bytes_with_timeout(
        &self,
        repo: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Result<Vec<u8>, GitError> {
        self.run_bytes_with_timeout(repo, args, timeout)
    }
}

/// Fluent builder scoped to a single repository path over [`GitOps`].
pub struct GitRepo<'a> {
    git: &'a dyn GitOps,
    repo: &'a Path,
    timeout_override: Option<Duration>,
}

impl<'a> GitRepo<'a> {
    /// Create a fluent repository handle targeting `repo`.
    pub fn new(git: &'a dyn GitOps, repo: &'a Path) -> Self {
        Self {
            git,
            repo,
            timeout_override: None,
        }
    }

    /// Override the configured `GitPolicy` timeout for this invocation.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout_override = Some(timeout);
        self
    }

    /// Build the exact wire [`ProcessRequest`] without executing it.
    pub fn build_request(&self, args: &[&str]) -> ProcessRequest {
        self.git
            .build_request(self.repo, args, self.timeout_override)
    }

    /// Execute `git -C <repo> <args...>` using the active policy and optional timeout override.
    pub fn run_bytes(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        match self.timeout_override {
            Some(limit) => self.git.run_bytes_with_timeout(self.repo, args, limit),
            None => self.git.run_bytes(self.repo, args),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::boot::memory::MemoryProcessClient;

    #[test]
    fn fluent_git_repo_builds_byte_identical_request_to_raw_git_client() {
        let double = MemoryProcessClient::new();
        double.push_exit(0, b"abc123\n", b"");

        let policy = GitPolicy::default().with_no_optional_locks(true);
        let client = GitClient::new(double.clone(), policy);
        let ops: &dyn GitOps = &client;

        let repo = Path::new("/tmp/repo");
        let timeout = Duration::from_secs(7);
        let args = &["rev-parse", "HEAD"];

        let expected = client.build_request(repo, args, Some(timeout));
        let built = ops.repo(repo).timeout(timeout).build_request(args);
        assert_eq!(built, expected);

        let out = ops.repo(repo).timeout(timeout).run_bytes(args).unwrap();
        assert_eq!(out, b"abc123\n");
        assert_eq!(double.recorded_requests(), vec![expected]);
    }
}
