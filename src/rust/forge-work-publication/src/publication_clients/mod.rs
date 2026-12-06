//! Narrow parent-only snapshot, Git and GitHub publication
//! providers (work_publication_clients.py): the F7 SnapshotPort
//! and ReviewGitPort implementations plus the pull-request
//! client. No credentials, arbitrary commands or remote URLs
//! originate in an agent result; GitHub authentication remains
//! in the trusted publisher's existing gh account.
//!
//! The command runner is the bounded, noninteractive parent
//! CLI: piped streams are drained on threads under one total
//! output cap and one deadline, the child runs in its own
//! process group, and termination goes through the worker
//! crate's terminate_and_reap. Raw diagnostics never leave
//! this port - failures surface only as PublicationError codes.

use crate::publication_config::PublicationConfig;
use forge_clients::boot::FacadeProvider;
use forge_clients::process::{
    Config as ProcessConfig, EnvPolicy, ProcessError, ProcessRequest, ProcessResponse, StdinPolicy,
    StdioPolicy, SystemProcessClient, TeardownPolicy, TimeoutPolicy,
};
use forge_core::io_client::IoClient;
use forge_work_worker::review_ports::{ReviewError, SourceIntegrationConflict};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MAX_FILES: usize = 20_000;
pub const MAX_WORKSPACE_BYTES: usize = 256 * 1024 * 1024;
pub(super) const MAX_COMMAND_OUTPUT: usize = 4 * 1024 * 1024;

/// A preserved private three-way source conflict, committed
/// only as unverified evidence (SourceIntegrationConflict,
/// code 'main_merge_conflict').
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceConflict {
    pub repository: PathBuf,
    pub candidate_commit: String,
    pub authored_commit: String,
    pub integration_base: String,
    pub conflict_paths: Vec<String>,
}

/// PublicationError: a stable machine code, or the conflict
/// payload. Python's SourceIntegrationConflict subclasses
/// PublicationError, so both travel in this one type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublicationError {
    Code(String),
    Conflict(SourceConflict),
}

impl PublicationError {
    pub fn new(code: &str) -> PublicationError {
        PublicationError::Code(code.to_string())
    }

    pub fn code(&self) -> &str {
        match self {
            PublicationError::Code(code) => code,
            PublicationError::Conflict(_) => "main_merge_conflict",
        }
    }
}

impl std::fmt::Display for PublicationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.code())
    }
}

impl std::error::Error for PublicationError {}

impl From<PublicationError> for ReviewError {
    fn from(error: PublicationError) -> ReviewError {
        match error {
            PublicationError::Code(code) => ReviewError::Code(code),
            PublicationError::Conflict(conflict) => {
                ReviewError::Conflict(SourceIntegrationConflict {
                    repository: conflict.repository,
                    candidate_commit: conflict.candidate_commit,
                    authored_commit: conflict.authored_commit,
                    integration_base: conflict.integration_base,
                    conflict_paths: conflict.conflict_paths,
                })
            }
        }
    }
}

pub type PublicationResult<T> = Result<T, PublicationError>;

pub(super) fn failed<T>(code: &str) -> PublicationResult<T> {
    Err(PublicationError::new(code))
}

/// The canonical-UUID identity check: the value must be a
/// string that round-trips through UUID parsing unchanged.
pub fn uuid(value: Option<&Value>) -> PublicationResult<String> {
    let text = value.and_then(Value::as_str).unwrap_or_default();
    match uuid::Uuid::parse_str(text) {
        Ok(parsed) if parsed.to_string() == text => Ok(text.to_string()),
        _ => failed("invalid_publication_identity"),
    }
}

pub(super) fn is_sha(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn text_of<'a>(job: &'a Value, key: &str) -> &'a str {
    job.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// branch_name: an explicit validated branch, else the
/// persistent policy branch for the job's profile, else the
/// machinery-owned `forge/task-<publication-id>` fallback.
pub fn branch_name(job: &Value, config: Option<&PublicationConfig>) -> PublicationResult<String> {
    let explicit = job.get("branch_name").and_then(Value::as_str);
    if let Some(explicit) = explicit.filter(|text| !text.is_empty()) {
        let validated = forge_work_worker::config_profile::validate_git_branch_name(explicit)
            .map_err(|_| PublicationError::new("invalid_publication_identity"))?;
        if validated == "main" {
            return failed("invalid_publication_identity");
        }
        return Ok(validated);
    }
    let persistent = config
        .map(|config| {
            config.branch_policy == forge_work_worker::agent_branch::PERSISTENT_BRANCH_POLICY
        })
        .unwrap_or(false);
    let legacy = text_of(job, "branch_publication_id").starts_with("legacy:");
    if persistent && !text_of(job, "agent_profile").is_empty() && !legacy {
        let config = config.expect("persistent checked");
        let policy = config
            .resolved_branch_policy()
            .map_err(|_| PublicationError::new("invalid_publication_identity"))?;
        return policy
            .resolve_branch(
                text_of(job, "project_alias"),
                text_of(job, "agent_profile"),
                false,
            )
            .map_err(|_| PublicationError::new("invalid_publication_identity"));
    }
    let publication = job
        .get("branch_publication_id")
        .filter(|value| !value.is_null())
        .or_else(|| job.get("target_publication_id"))
        .or_else(|| job.get("publication_id"));
    Ok(format!("forge/task-{}", uuid(publication)?))
}

/// artifact_guard: reject private, generated or credential
/// material in a snapshot artifact.
pub fn artifact_guard(path: &str, data: &[u8]) -> PublicationResult<()> {
    const PRIVATE_PARTS: [&str; 5] = [".ssh", ".gemini", ".codex", ".pgpass", ".netrc"];
    const CACHE_PARTS: [&str; 8] = [
        "node_modules",
        "target",
        "__pycache__",
        ".venv",
        ".cache",
        ".pytest_cache",
        ".mypy_cache",
        ".ruff_cache",
    ];
    let parts: Vec<String> = path.split('/').map(|part| part.to_lowercase()).collect();
    let private_or_cache = parts
        .iter()
        .any(|part| PRIVATE_PARTS.contains(&part.as_str()) || CACHE_PARTS.contains(&part.as_str()));
    let gh_config = parts
        .windows(2)
        .any(|pair| pair[0] == ".config" && pair[1] == "gh");
    let env_file = parts.iter().any(|part| {
        (part == ".env" || part.starts_with(".env."))
            && !part.ends_with(".example")
            && !part.ends_with(".sample")
            && !part.ends_with(".template")
    });
    let suffix = path
        .rsplit_once('.')
        .map(|(_, suffix)| suffix.to_lowercase())
        .unwrap_or_default();
    let model_weight = ["gguf", "safetensors", "ckpt", "onnx"].contains(&suffix.as_str());
    if private_or_cache || gh_config || env_file || model_weight {
        return failed("private_or_generated_artifact");
    }
    if find_private_key(data).is_some() {
        return failed("private_key_artifact");
    }
    for token in find_access_tokens(data) {
        // Repeated placeholder glyphs in examples are not an
        // actual token.
        let prefixes: [&[u8]; 8] = [
            b"github_pat_",
            b"ghp_",
            b"gho_",
            b"ghu_",
            b"ghs_",
            b"ghr_",
            b"AIza",
            b"ya29.",
        ];
        let prefix = prefixes
            .iter()
            .find(|prefix| token.starts_with(prefix))
            .expect("token prefixes are exhaustive");
        let body = &token[prefix.len()..];
        let distinct: std::collections::HashSet<u8> =
            body.iter().map(|b| b.to_ascii_lowercase()).collect();
        if distinct.len() >= 4 {
            return failed("access_token_artifact");
        }
    }
    Ok(())
}

/// The PRIVATE KEY marker scan (same shape as the console
/// redaction scanner in cicd_artifacts): the BEGIN line, a
/// newline, then at least 32 base64 characters and a newline.
pub(super) fn find_private_key(data: &[u8]) -> Option<usize> {
    let labels: [&[u8]; 6] = [b"RSA ", b"EC ", b"DSA ", b"OPENSSH ", b"ENCRYPTED ", b""];
    let mut search = 0;
    while let Some(offset) = find_subslice(&data[search..], b"-----BEGIN ") {
        let start = search + offset;
        let after = start + b"-----BEGIN ".len();
        for label in labels {
            if !data[after..].starts_with(label) {
                continue;
            }
            let tail = &data[after + label.len()..];
            if !tail.starts_with(b"PRIVATE KEY-----") {
                continue;
            }
            let mut rest = &tail[b"PRIVATE KEY-----".len()..];
            if rest.starts_with(b"\r\n") {
                rest = &rest[2..];
            } else if rest.starts_with(b"\n") {
                rest = &rest[1..];
            } else {
                continue;
            }
            let body: usize = rest
                .iter()
                .take_while(|b| {
                    b.is_ascii_alphanumeric() || **b == b'+' || **b == b'/' || **b == b'='
                })
                .count();
            if body >= 32 && (rest[body..].starts_with(b"\n") || rest[body..].starts_with(b"\r\n"))
            {
                return Some(start);
            }
        }
        search = start + 1;
    }
    None
}

pub(super) fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Access-token shapes: gh[pousr]_ + 36, github_pat_ + 70+,
/// AIza + 35, ya29. + 40+ word characters.
pub(super) fn find_access_tokens(data: &[u8]) -> Vec<&[u8]> {
    let mut found = Vec::new();
    let mut index = 0;
    while index < data.len() {
        let rest = &data[index..];
        let matched = match_token_at(rest);
        match matched {
            Some(len) => {
                found.push(&rest[..len]);
                index += len;
            }
            None => index += 1,
        }
    }
    found
}

pub(super) fn match_token_at(data: &[u8]) -> Option<usize> {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let count =
        |data: &[u8], accept: &dyn Fn(u8) -> bool| data.iter().take_while(|b| accept(**b)).count();
    if data.len() >= 5 && &data[..2] == b"gh" && data[3] == b'_' && b"pousr".contains(&data[2]) {
        let body = count(&data[4..], &|b: u8| b.is_ascii_alphanumeric());
        if body >= 36 {
            return Some(4 + 36);
        }
    }
    if data.starts_with(b"github_pat_") {
        let body = count(&data[11..], &word);
        if body >= 70 {
            return Some(11 + body);
        }
    }
    if data.starts_with(b"AIza") {
        let body = count(&data[4..], &|b: u8| word(b) || b == b'-');
        if body >= 35 {
            return Some(4 + 35);
        }
    }
    if data.starts_with(b"ya29.") {
        let body = count(&data[5..], &|b: u8| word(b) || b == b'-');
        if body >= 40 {
            return Some(5 + body);
        }
    }
    None
}

/// safe_relative: a snapshot path must be a canonical
/// relative POSIX path with no dot segments, no .git, no
/// control characters and at most 1024 UTF-8 bytes.
pub fn safe_relative(value: &str) -> PublicationResult<PathBuf> {
    let parts: Vec<&str> = value.split('/').collect();
    let invalid = value.is_empty()
        || value.starts_with('/')
        || parts.iter().any(|part| {
            part.is_empty() || *part == "." || *part == ".." || part.to_lowercase() == ".git"
        })
        || value.len() > 1024
        || value.chars().any(|c| (c as u32) < 32);
    if invalid {
        return failed("unsafe_artifact_path");
    }
    Ok(parts.iter().collect())
}

/// safe_link: a symlink target must stay inside the tree and
/// never pass through a .git segment.
pub fn safe_link(path: &str, target: &str) -> PublicationResult<()> {
    if target.is_empty() || target.starts_with('/') || target.contains('\0') {
        return failed("unsafe_artifact_symlink");
    }
    let parent_depth = path.split('/').count().saturating_sub(1) as i64;
    let mut depth = parent_depth;
    for part in target.split('/') {
        match part {
            ".." => depth -= 1,
            "" | "." => {}
            other => {
                if other.to_lowercase() == ".git" {
                    return failed("unsafe_artifact_symlink");
                }
                depth += 1;
            }
        }
        if depth < 0 {
            return failed("unsafe_artifact_symlink");
        }
    }
    Ok(())
}

/// The bounded parent-CLI port: run argv with a replacement
/// environment, optional stdin bytes and a deadline; return
/// stdout. Implementations raise only PublicationError codes.
pub trait CommandExecutor: Send {
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>>;
}

/// The production executor (work_publication_clients.command) backed by `forge-process`.
pub struct ProcessCommandExecutor<P = SystemProcessClient> {
    pub(super) client: P,
}

impl Default for ProcessCommandExecutor<SystemProcessClient> {
    fn default() -> Self {
        Self::new(SystemProcessClient::new(ProcessConfig::default()))
    }
}

impl<P> ProcessCommandExecutor<P> {
    pub fn new(client: P) -> Self {
        Self { client }
    }

    pub fn build_request(
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> ProcessRequest {
        let secs = if timeout_seconds.is_finite() {
            timeout_seconds.max(0.1)
        } else {
            0.1
        };
        ProcessRequest {
            argv: argv.to_vec(),
            cwd: cwd.map(Path::to_path_buf),
            env: EnvPolicy::Cleared {
                retain: Vec::new(),
                set: env.iter().cloned().collect::<BTreeMap<_, _>>(),
            },
            stdin: match data {
                Some(bytes) => StdinPolicy::Bytes(bytes.to_vec()),
                None => StdinPolicy::Null,
            },
            stdio: StdioPolicy::Capture {
                max_stdout: Some(MAX_COMMAND_OUTPUT),
                max_stderr: Some(MAX_COMMAND_OUTPUT),
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs_f64(secs)),
            teardown: TeardownPolicy::ProcessGroup {
                grace: Duration::from_secs(2),
                kill_wait: Duration::from_secs(2),
            },
            credentials: None,
        }
    }
}

fn execute_process_request<P>(
    client: &P,
    argv: &[String],
    env: &[(String, String)],
    cwd: Option<&Path>,
    data: Option<&[u8]>,
    timeout_seconds: f64,
) -> PublicationResult<Vec<u8>>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError>
        + ?Sized,
{
    let req = ProcessCommandExecutor::<SystemProcessClient>::build_request(
        argv,
        env,
        cwd,
        data,
        timeout_seconds,
    );
    let response = match client.execute(req) {
        Ok(resp) => resp,
        Err(
            ProcessError::CleanupUnconfirmed(_)
            | ProcessError::TimedOut {
                cleanup_confirmed: false,
                ..
            },
        ) => return failed("publication_launcher_uncertain"),
        Err(ProcessError::TimedOut {
            cleanup_confirmed: true,
            ..
        }) => return failed("publication_command_timeout"),
        Err(_) => return failed("publication_command_unavailable"),
    };
    if !response.cleanup_confirmed {
        return failed("publication_launcher_uncertain");
    }
    if response.stdout_truncated
        || response.stderr_truncated
        || response.stdout.len().saturating_add(response.stderr.len()) > MAX_COMMAND_OUTPUT
    {
        return failed("publication_command_output_limit");
    }
    if !response.status.success() {
        return failed("publication_command_failed");
    }
    Ok(response.stdout)
}

impl<P> CommandExecutor for ProcessCommandExecutor<P>
where
    P: IoClient<Request = ProcessRequest, Response = ProcessResponse, Error = ProcessError> + Send,
{
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        execute_process_request(&self.client, argv, env, cwd, data, timeout_seconds)
    }
}

/// Facade-backed `CommandExecutor` delegating to the core process facade.
#[derive(Clone, Debug)]
pub struct FacadeCommandExecutor(FacadeProvider);

impl FacadeCommandExecutor {
    pub fn new(facade: FacadeProvider) -> Self {
        Self(facade)
    }
}

impl CommandExecutor for FacadeCommandExecutor {
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        let client = self
            .0
            .process()
            .map_err(|_| PublicationError::new("publication_command_unavailable"))?;
        execute_process_request(client.raw().as_ref(), argv, env, cwd, data, timeout_seconds)
    }
}

/// A call-shaped executor for tests and composition: the
/// Python providers take execute=command as a parameter.
pub struct CallableExecutor<F>(pub F);

impl<F> CommandExecutor for CallableExecutor<F>
where
    F: FnMut(
            &[String],
            &[(String, String)],
            Option<&Path>,
            Option<&[u8]>,
            f64,
        ) -> PublicationResult<Vec<u8>>
        + Send,
{
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        (self.0)(argv, env, cwd, data, timeout_seconds)
    }
}

/// parent_environment: the trusted publisher's fixed
/// environment (gh account under the worker's home).
pub fn parent_environment(config: &PublicationConfig) -> Vec<(String, String)> {
    let pair = |key: &str, value: &str| (key.to_string(), value.to_string());
    vec![
        pair("PATH", "/usr/bin:/bin"),
        pair("LANG", "C.UTF-8"),
        pair("LC_ALL", "C.UTF-8"),
        pair("HOME", &config.worker.account.home.to_string_lossy()),
        pair("GH_CONFIG_DIR", &config.github_config_dir.to_string_lossy()),
        pair("GH_HOST", "github.com"),
        pair("GH_PROMPT_DISABLED", "1"),
        pair("GIT_TERMINAL_PROMPT", "0"),
        pair("GIT_CONFIG_NOSYSTEM", "1"),
        pair("GIT_CONFIG_GLOBAL", "/dev/null"),
        pair("GIT_AUTHOR_NAME", &config.commit_name),
        pair("GIT_COMMITTER_NAME", &config.commit_name),
        pair("GIT_AUTHOR_EMAIL", &config.commit_email),
        pair("GIT_COMMITTER_EMAIL", &config.commit_email),
    ]
}

mod git_prepare;
mod git_repo;
mod github;
pub(crate) mod main_ref;
mod snapshot;

pub use git_repo::{utc_now_iso, GitRepositoryProvider, RemoteUrlFactory};
pub use github::{CodingWorkspacesAdapter, GitHubPullRequestClient, SharedSnapshots};
pub use snapshot::{
    project_path, BranchSyncRecord, InspectedWorkspace, ProviderError, ProviderResult,
    PublicationBranchPort, PublicationPullRequestsPort, SnapshotWorkspacesPort,
    WorkspaceSnapshotProvider,
};

#[cfg(test)]
mod offline_snapshot_tests;
#[cfg(test)]
mod tests;
