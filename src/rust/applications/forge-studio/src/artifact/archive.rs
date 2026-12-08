//! Bounded `git archive` reads for an approved pinned revision.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy, StdioPolicy,
    SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;

use super::limits::{BUILD_SECONDS, MAX_ARCHIVE};

/// Build the universal `forge-process` request for reading a bounded `git archive`
/// tar stream from an approved pinned revision.
pub fn archive_request(repository: &Path, revision: &str, directory: &str) -> ProcessRequest {
    ProcessRequest {
        argv: vec![
            "/usr/bin/git".to_string(),
            "--no-optional-locks".to_string(),
            "-C".to_string(),
            repository.to_string_lossy().into_owned(),
            "archive".to_string(),
            "--format=tar".to_string(),
            revision.to_string(),
            "--".to_string(),
            directory.to_string(),
        ],
        cwd: None,
        env: EnvPolicy::Cleared {
            retain: Vec::new(),
            set: BTreeMap::from([
                ("PATH".to_string(), "/usr/bin".to_string()),
                ("LANG".to_string(), "C".to_string()),
                ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
                ("GIT_CONFIG_GLOBAL".to_string(), "/dev/null".to_string()),
                ("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()),
            ]),
        },
        stdin: StdinPolicy::Null,
        stdio: StdioPolicy::Capture {
            max_stdout: Some(MAX_ARCHIVE),
            max_stderr: None,
            discard_stderr: true,
        },
        timeout: TimeoutPolicy::Bounded(Duration::from_secs(BUILD_SECONDS)),
        teardown: TeardownPolicy::KillChild,
        credentials: None,
    }
}

/// Read a bounded `git archive` through any universal process `IoClient`.
pub fn read_archive_with<C>(
    client: &C,
    repository: &Path,
    revision: &str,
    directory: &str,
) -> Result<Vec<u8>, String>
where
    C: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    let response = client
        .execute(archive_request(repository, revision, directory))
        .map_err(|err| match err {
            ProcessError::TimedOut { .. } => "git archive timed out".to_string(),
            other => other.to_string(),
        })?;
    if !response.status.success() {
        return Err("git archive failed".to_string());
    }
    if response.stdout_truncated || response.stdout.len() > MAX_ARCHIVE {
        return Err("git archive exceeds limit".to_string());
    }
    Ok(response.stdout)
}

/// Read a bounded `git archive` through the core process facade.
pub fn read_archive_with_facade(
    facade: &FacadeProvider,
    repository: &Path,
    revision: &str,
    directory: &str,
) -> Result<Vec<u8>, String> {
    let client = facade.process().map_err(|err| err.to_string())?;
    read_archive_with(client.raw().as_ref(), repository, revision, directory)
}

pub(super) fn read_archive(
    repository: &Path,
    revision: &str,
    directory: &str,
) -> Result<Vec<u8>, String> {
    read_archive_with(
        &SystemProcessClient::default(),
        repository,
        revision,
        directory,
    )
}
