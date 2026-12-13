//! Idempotent startup hygiene checks for `forge-mac-drive-worker`.
//!
//! Codifies two previously hand-verified Mac worker invariants:
//! 1. Mirror git remote (`origin` or configured `git_remote`): verifies or converges
//!    `remote.<name>.url` to a single exact URL without duplicating entries; a correctly
//!    configured mirror runs zero mutating git commands.
//! 2. Deploy-key presence: resolves the SSH deploy key from explicit config and/or
//!    `git_ssh_command` (`-i` / `-o IdentityFile=`), verifies it exists as a non-empty
//!    regular file via `FsOps`, and never modifies or logs key material.

use forge_clients::fs::FsOps;
use forge_core::io_client::IoClient;
use forge_work::worker::drive_ingest::{DriveIngestCommandOutput, DriveIngestCommandRequest};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Typed inputs describing the mirror remote and deploy-key invariants for one Mac worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacDriveHygieneSpec {
    pub repo_mirror_dir: PathBuf,
    pub git_binary: String,
    pub git_remote: String,
    pub expected_remote_url: Option<String>,
    pub git_ssh_command: Option<String>,
    pub deploy_key_path: Option<PathBuf>,
    pub git_timeout_secs: u64,
}

/// Observable outcome of ensuring the mirror repository's configured remote URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MirrorRemoteEnsureOutcome {
    /// Remote already pointed to the single expected URL; zero mutating commands were run.
    Unchanged { remote: String, url: String },
    /// Remote was absent and was added with the expected URL.
    Added { remote: String, url: String },
    /// Remote pointed to a different single URL and was updated in place.
    Updated {
        remote: String,
        previous_urls: Vec<String>,
        url: String,
    },
    /// Remote had multiple/duplicate URLs and was collapsed to the single expected URL.
    Deduplicated {
        remote: String,
        previous_urls: Vec<String>,
        url: String,
    },
}

/// Read-only verification receipt for the Mac worker's SSH deploy key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeployKeyStatus {
    pub path: PathBuf,
    pub byte_len: usize,
}

/// Combined receipt returned by `ensure_mac_drive_hygiene`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacDriveHygieneReport {
    pub mirror_remote: MirrorRemoteEnsureOutcome,
    pub deploy_key: DeployKeyStatus,
}

/// Actionable hygiene errors when a Mac worker mirror or deploy key cannot be verified or repaired.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MacDriveHygieneError {
    InvalidConfig(String),
    MirrorRemoteMissing {
        remote: String,
    },
    MirrorRemoteDuplicated {
        remote: String,
        urls: Vec<String>,
    },
    MirrorGitFailed {
        step: &'static str,
        detail: String,
    },
    DeployKeyNotConfigured,
    DeployKeyPathMismatch {
        configured: PathBuf,
        ssh_command: PathBuf,
    },
    DeployKeyMissing {
        path: PathBuf,
    },
    DeployKeyEmpty {
        path: PathBuf,
    },
    DeployKeyUnreadable {
        path: PathBuf,
        detail: String,
    },
}

impl fmt::Display for MacDriveHygieneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid mac drive hygiene config: {msg}"),
            Self::MirrorRemoteMissing { remote } => {
                write!(f, "mirror git remote `{remote}` is missing")
            }
            Self::MirrorRemoteDuplicated { remote, urls } => write!(
                f,
                "mirror git remote `{remote}` has {} duplicate URLs",
                urls.len()
            ),
            Self::MirrorGitFailed { step, detail } => {
                write!(f, "mirror git hygiene step `{step}` failed: {detail}")
            }
            Self::DeployKeyNotConfigured => {
                write!(
                    f,
                    "deploy key path is not configured in config or git_ssh_command"
                )
            }
            Self::DeployKeyPathMismatch {
                configured,
                ssh_command,
            } => write!(
                f,
                "deploy_key_path `{}` disagrees with git_ssh_command identity `{}`",
                configured.display(),
                ssh_command.display()
            ),
            Self::DeployKeyMissing { path } => {
                write!(f, "deploy key file is missing at `{}`", path.display())
            }
            Self::DeployKeyEmpty { path } => {
                write!(f, "deploy key file is empty at `{}`", path.display())
            }
            Self::DeployKeyUnreadable { path, detail } => {
                write!(
                    f,
                    "deploy key file at `{}` is unreadable: {detail}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for MacDriveHygieneError {}

/// Extract the SSH identity key path (`-i <path>`, `-i<path>`, or `-o IdentityFile=<path>`)
/// from a configured `git_ssh_command` string.
pub fn extract_ssh_identity_file(
    git_ssh_command: &str,
) -> Result<Option<PathBuf>, MacDriveHygieneError> {
    if git_ssh_command.chars().any(char::is_control) {
        return Err(MacDriveHygieneError::InvalidConfig(
            "git_ssh_command must not contain control characters".into(),
        ));
    }
    let tokens = split_shell_tokens(git_ssh_command)?;
    let mut found: Option<PathBuf> = None;
    let mut idx = 1usize; // skip ssh binary token at index 0
    while idx < tokens.len() {
        let tok = tokens[idx].as_str();
        let candidate = if tok == "-i" {
            idx += 1;
            let val = tokens.get(idx).ok_or_else(|| {
                MacDriveHygieneError::InvalidConfig(
                    "git_ssh_command `-i` flag requires a key path".into(),
                )
            })?;
            Some(val.as_str())
        } else if let Some(rest) = tok.strip_prefix("-i") {
            if rest.is_empty() {
                None
            } else {
                Some(rest)
            }
        } else if tok == "-o" {
            idx += 1;
            let opt = tokens.get(idx).ok_or_else(|| {
                MacDriveHygieneError::InvalidConfig(
                    "git_ssh_command `-o` flag requires an option value".into(),
                )
            })?;
            parse_identity_file_option(opt)
        } else if let Some(rest) = tok.strip_prefix("-o") {
            parse_identity_file_option(rest)
        } else {
            None
        };

        if let Some(raw_path) = candidate {
            if raw_path.trim().is_empty() {
                return Err(MacDriveHygieneError::InvalidConfig(
                    "git_ssh_command identity file path must not be blank".into(),
                ));
            }
            let path = PathBuf::from(raw_path);
            if let Some(prev) = &found {
                if prev != &path {
                    return Err(MacDriveHygieneError::InvalidConfig(
                        "git_ssh_command specifies multiple distinct identity files".into(),
                    ));
                }
            } else {
                found = Some(path);
            }
        }
        idx += 1;
    }
    Ok(found)
}

/// Idempotently verify that the configured SSH deploy key exists as a non-empty regular file.
/// Never writes, modifies, or exposes key bytes.
pub fn ensure_deploy_key<F: FsOps>(
    deploy_key_path: Option<&Path>,
    git_ssh_command: Option<&str>,
    fs: &F,
) -> Result<DeployKeyStatus, MacDriveHygieneError> {
    let ssh_key = match git_ssh_command {
        Some(cmd) => extract_ssh_identity_file(cmd)?,
        None => None,
    };

    let resolved = match (deploy_key_path, ssh_key) {
        (Some(configured), Some(from_ssh)) => {
            if configured != from_ssh.as_path() {
                return Err(MacDriveHygieneError::DeployKeyPathMismatch {
                    configured: configured.to_path_buf(),
                    ssh_command: from_ssh,
                });
            }
            configured.to_path_buf()
        }
        (Some(configured), None) => configured.to_path_buf(),
        (None, Some(from_ssh)) => from_ssh,
        (None, None) => return Err(MacDriveHygieneError::DeployKeyNotConfigured),
    };

    validate_absolute_no_traversal("deploy_key_path", &resolved)?;

    let is_file =
        fs.is_file(resolved.clone())
            .map_err(|e| MacDriveHygieneError::DeployKeyUnreadable {
                path: resolved.clone(),
                detail: e.to_string(),
            })?;
    if !is_file {
        return Err(MacDriveHygieneError::DeployKeyMissing { path: resolved });
    }

    let bytes =
        fs.read_bytes(resolved.clone())
            .map_err(|e| MacDriveHygieneError::DeployKeyUnreadable {
                path: resolved.clone(),
                detail: e.to_string(),
            })?;
    if bytes.is_empty() || bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(MacDriveHygieneError::DeployKeyEmpty { path: resolved });
    }

    Ok(DeployKeyStatus {
        path: resolved,
        byte_len: bytes.len(),
    })
}

/// Idempotently ensure the bare mirror repository's configured remote (`origin` by default)
/// points to the exact expected URL without duplicate `remote.<name>.url` entries.
///
/// - When the remote already matches `expected_remote_url` as a single entry, zero mutating
///   git commands are executed (`MirrorRemoteEnsureOutcome::Unchanged`).
/// - When the remote is absent and `expected_remote_url` is set, adds it via `git remote add`.
/// - When the remote drifted to a different single URL, updates it via `git remote set-url`.
/// - When duplicate URL entries exist, collapses them to the single expected URL via
///   `git config --replace-all`.
/// - When `expected_remote_url` is `None`, verifies the remote exists with a single non-empty URL.
pub fn ensure_mirror_remote<P>(
    spec: &MacDriveHygieneSpec,
    process: &P,
) -> Result<MirrorRemoteEnsureOutcome, MacDriveHygieneError>
where
    P: IoClient<
        Request = DriveIngestCommandRequest,
        Response = DriveIngestCommandOutput,
        Error = String,
    >,
{
    validate_mirror_spec(spec)?;

    let mirror_dir = spec.repo_mirror_dir.to_str().ok_or_else(|| {
        MacDriveHygieneError::InvalidConfig("repo_mirror_dir must be valid UTF-8".into())
    })?;
    let config_key = format!("remote.{}.url", spec.git_remote);

    let inspect_out = run_git(
        spec,
        process,
        "inspect_remote",
        &["--git-dir", mirror_dir, "config", "--get-all", &config_key],
    )?;

    let existing_urls: Vec<String> = match inspect_out.exit_code {
        0 => String::from_utf8_lossy(&inspect_out.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect(),
        1 if inspect_out.stdout.is_empty() => Vec::new(),
        code => {
            return Err(MacDriveHygieneError::MirrorGitFailed {
                step: "inspect_remote",
                detail: format_git_failure(code, &inspect_out),
            });
        }
    };

    let Some(expected_url) = spec.expected_remote_url.as_deref() else {
        return match existing_urls.as_slice() {
            [] => Err(MacDriveHygieneError::MirrorRemoteMissing {
                remote: spec.git_remote.clone(),
            }),
            [single] => Ok(MirrorRemoteEnsureOutcome::Unchanged {
                remote: spec.git_remote.clone(),
                url: single.clone(),
            }),
            _ => Err(MacDriveHygieneError::MirrorRemoteDuplicated {
                remote: spec.git_remote.clone(),
                urls: existing_urls,
            }),
        };
    };

    if existing_urls.len() == 1 && existing_urls[0] == expected_url {
        return Ok(MirrorRemoteEnsureOutcome::Unchanged {
            remote: spec.git_remote.clone(),
            url: expected_url.to_string(),
        });
    }

    if existing_urls.is_empty() {
        let out = run_git(
            spec,
            process,
            "add_remote",
            &[
                "--git-dir",
                mirror_dir,
                "remote",
                "add",
                "--",
                &spec.git_remote,
                expected_url,
            ],
        )?;
        if out.exit_code != 0 {
            return Err(MacDriveHygieneError::MirrorGitFailed {
                step: "add_remote",
                detail: format_git_failure(out.exit_code, &out),
            });
        }
        return Ok(MirrorRemoteEnsureOutcome::Added {
            remote: spec.git_remote.clone(),
            url: expected_url.to_string(),
        });
    }

    if existing_urls.len() == 1 {
        let out = run_git(
            spec,
            process,
            "update_remote",
            &[
                "--git-dir",
                mirror_dir,
                "remote",
                "set-url",
                "--",
                &spec.git_remote,
                expected_url,
            ],
        )?;
        if out.exit_code != 0 {
            return Err(MacDriveHygieneError::MirrorGitFailed {
                step: "update_remote",
                detail: format_git_failure(out.exit_code, &out),
            });
        }
        return Ok(MirrorRemoteEnsureOutcome::Updated {
            remote: spec.git_remote.clone(),
            previous_urls: existing_urls,
            url: expected_url.to_string(),
        });
    }

    let out = run_git(
        spec,
        process,
        "deduplicate_remote",
        &[
            "--git-dir",
            mirror_dir,
            "config",
            "--replace-all",
            &config_key,
            expected_url,
        ],
    )?;
    if out.exit_code != 0 {
        return Err(MacDriveHygieneError::MirrorGitFailed {
            step: "deduplicate_remote",
            detail: format_git_failure(out.exit_code, &out),
        });
    }
    Ok(MirrorRemoteEnsureOutcome::Deduplicated {
        remote: spec.git_remote.clone(),
        previous_urls: existing_urls,
        url: expected_url.to_string(),
    })
}

/// Run both Mac worker startup hygiene operations (deploy key check first, then mirror remote).
pub fn ensure_mac_drive_hygiene<F, P>(
    spec: &MacDriveHygieneSpec,
    fs: &F,
    process: &P,
) -> Result<MacDriveHygieneReport, MacDriveHygieneError>
where
    F: FsOps,
    P: IoClient<
        Request = DriveIngestCommandRequest,
        Response = DriveIngestCommandOutput,
        Error = String,
    >,
{
    let deploy_key = ensure_deploy_key(
        spec.deploy_key_path.as_deref(),
        spec.git_ssh_command.as_deref(),
        fs,
    )?;
    let mirror_remote = ensure_mirror_remote(spec, process)?;
    Ok(MacDriveHygieneReport {
        mirror_remote,
        deploy_key,
    })
}

fn run_git<P>(
    spec: &MacDriveHygieneSpec,
    process: &P,
    step: &'static str,
    args: &[&str],
) -> Result<DriveIngestCommandOutput, MacDriveHygieneError>
where
    P: IoClient<
        Request = DriveIngestCommandRequest,
        Response = DriveIngestCommandOutput,
        Error = String,
    >,
{
    let mut argv = Vec::with_capacity(args.len() + 1);
    argv.push(spec.git_binary.clone());
    argv.extend(args.iter().map(|a| (*a).to_string()));
    let req = DriveIngestCommandRequest::sanitized(
        argv,
        None,
        spec.git_timeout_secs,
        spec.git_ssh_command.as_deref(),
    );
    process
        .execute(req)
        .map_err(|detail| MacDriveHygieneError::MirrorGitFailed { step, detail })
}

fn validate_mirror_spec(spec: &MacDriveHygieneSpec) -> Result<(), MacDriveHygieneError> {
    validate_absolute_no_traversal("repo_mirror_dir", &spec.repo_mirror_dir)?;
    if spec.git_binary.trim().is_empty() {
        return Err(MacDriveHygieneError::InvalidConfig(
            "git_binary must not be blank".into(),
        ));
    }
    if spec.git_remote.is_empty()
        || spec.git_remote.len() > 64
        || spec.git_remote.starts_with('-')
        || !spec
            .git_remote
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(MacDriveHygieneError::InvalidConfig(
            "git_remote must be a safe 1..=64 ASCII identifier".into(),
        ));
    }
    if !(5..=3_600).contains(&spec.git_timeout_secs) {
        return Err(MacDriveHygieneError::InvalidConfig(
            "git_timeout_secs must be between 5 and 3600 seconds".into(),
        ));
    }
    if let Some(url) = &spec.expected_remote_url {
        validate_remote_url(url)?;
    }
    Ok(())
}

pub(super) fn validate_remote_url(url: &str) -> Result<(), MacDriveHygieneError> {
    if url.trim().is_empty()
        || url.len() > 512
        || url.starts_with('-')
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(MacDriveHygieneError::InvalidConfig(
            "git_remote_url must be a non-blank 1..=512 byte URL without whitespace or control chars"
                .into(),
        ));
    }
    Ok(())
}

fn validate_absolute_no_traversal(field: &str, path: &Path) -> Result<(), MacDriveHygieneError> {
    if path.as_os_str().is_empty() || !path.is_absolute() {
        return Err(MacDriveHygieneError::InvalidConfig(format!(
            "{field} must be an absolute path"
        )));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(MacDriveHygieneError::InvalidConfig(format!(
            "{field} must not contain parent traversal components"
        )));
    }
    Ok(())
}

fn parse_identity_file_option(opt: &str) -> Option<&str> {
    let (key, val) = opt.split_once('=')?;
    if key.eq_ignore_ascii_case("IdentityFile") {
        Some(val)
    } else {
        None
    }
}

fn split_shell_tokens(input: &str) -> Result<Vec<String>, MacDriveHygieneError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut has_token = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            has_token = true;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                current.push(ch);
            }
            has_token = true;
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => escaped = true,
                _ => current.push(ch),
            }
            has_token = true;
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                has_token = true;
            }
            '\'' => {
                in_single = true;
                has_token = true;
            }
            '"' => {
                in_double = true;
                has_token = true;
            }
            c if c.is_whitespace() => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            _ => {
                current.push(ch);
                has_token = true;
            }
        }
    }
    if in_single || in_double || escaped {
        return Err(MacDriveHygieneError::InvalidConfig(
            "git_ssh_command has an unterminated quote or escape".into(),
        ));
    }
    if has_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn format_git_failure(exit_code: i32, out: &DriveIngestCommandOutput) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        format!("exit code {exit_code}")
    } else {
        let bounded: String = detail.chars().take(240).collect();
        format!("exit code {exit_code}: {bounded}")
    }
}
