//! Strict JSON configuration parser and invariants for `forge-mac-drive-worker`.

use super::hygiene::{validate_remote_url, MacDriveHygieneSpec};
use forge_work::worker::drive_ingest::DriveIngestExecutorConfig;
use serde_json::{Map, Value};
use std::path::PathBuf;

const MAX_CONFIG_BYTES: usize = 64 * 1024;
const ALLOWED_KEYS: [&str; 22] = [
    "worker_id",
    "dispatch_url",
    "credential_file",
    "jetstream_url",
    "jetstream_credential_dir",
    "lease_ttl_secs",
    "pull_wait_ms",
    "poll_when_idle",
    "drive_mount_root",
    "repo_mirror_dir",
    "scratch_worktree_root",
    "git_binary",
    "git_remote",
    "git_remote_url",
    "git_author_name",
    "git_author_email",
    "git_ssh_command",
    "deploy_key_path",
    "plan_commit_subdir",
    "candidate_test_argv",
    "pull_request_verify_argv",
    "verify_timeout_secs",
];

/// Validated daemon configuration for `forge-mac-drive-worker`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacDriveWorkerConfig {
    pub dispatch_url: String,
    pub credential_file: PathBuf,
    pub jetstream_url: String,
    pub jetstream_credential_dir: PathBuf,
    pub lease_ttl_secs: u64,
    pub pull_wait_ms: u64,
    pub poll_when_idle: bool,
    pub git_remote_url: Option<String>,
    pub deploy_key_path: Option<PathBuf>,
    pub executor: DriveIngestExecutorConfig,
}

impl MacDriveWorkerConfig {
    pub fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        if raw.is_empty() || raw.len() > MAX_CONFIG_BYTES {
            return Err("mac drive worker config size is outside 1..=65536 bytes".into());
        }
        let doc = forge_ci_common::strict_json::strict_parse(raw)
            .map_err(|_| "mac drive worker config is not strict JSON")?;
        Self::from_json_value(&doc)
    }

    pub fn from_json_value(doc: &Value) -> Result<Self, String> {
        let obj = doc
            .as_object()
            .ok_or("mac drive worker config must be a JSON object")?;
        for key in obj.keys() {
            if key != "git_timeout_secs" && !ALLOWED_KEYS.contains(&key.as_str()) {
                return Err(format!("unknown field `{key}` in mac drive worker config"));
            }
        }
        let dispatch_url = req_str(obj, "dispatch_url")?;
        if !valid_dispatch_url(&dispatch_url) {
            return Err(
                "dispatch_url must be an http(s) URL ending in `/forge/v1/dispatch`".into(),
            );
        }
        let credential_file = PathBuf::from(req_str(obj, "credential_file")?);
        if !credential_file.is_absolute() {
            return Err("credential_file must be an absolute path".into());
        }
        let jetstream_url = req_str(obj, "jetstream_url")?;
        if !jetstream_url.starts_with("nats://") || jetstream_url.len() < 10 {
            return Err("jetstream_url must start with `nats://`".into());
        }
        let jetstream_credential_dir = PathBuf::from(req_str(obj, "jetstream_credential_dir")?);
        if !jetstream_credential_dir.is_absolute() {
            return Err("jetstream_credential_dir must be an absolute path".into());
        }
        let lease_ttl_secs = opt_u64(obj, "lease_ttl_secs", 300)?;
        if !(5..=86_400).contains(&lease_ttl_secs) {
            return Err("lease_ttl_secs must be between 5 and 86400".into());
        }
        let pull_wait_ms = opt_u64(obj, "pull_wait_ms", 1_000)?;
        if !(25..=30_000).contains(&pull_wait_ms) {
            return Err("pull_wait_ms must be between 25 and 30000".into());
        }
        let poll_when_idle = opt_bool(obj, "poll_when_idle", false)?;
        let git_remote_url = opt_str(obj, "git_remote_url")?;
        if let Some(url) = &git_remote_url {
            validate_remote_url(url).map_err(|e| e.to_string())?;
        }
        let deploy_key_path = opt_str(obj, "deploy_key_path")?.map(PathBuf::from);
        if let Some(key_path) = &deploy_key_path {
            if !key_path.is_absolute() {
                return Err("deploy_key_path must be an absolute path".into());
            }
        }

        let executor = DriveIngestExecutorConfig {
            worker_id: req_str(obj, "worker_id")?,
            drive_mount_root: PathBuf::from(req_str(obj, "drive_mount_root")?),
            repo_mirror_dir: PathBuf::from(req_str(obj, "repo_mirror_dir")?),
            scratch_worktree_root: PathBuf::from(req_str(obj, "scratch_worktree_root")?),
            git_binary: opt_str(obj, "git_binary")?.unwrap_or_else(|| "git".into()),
            git_remote: opt_str(obj, "git_remote")?.unwrap_or_else(|| "origin".into()),
            git_author_name: opt_str(obj, "git_author_name")?
                .unwrap_or_else(|| "Forge Mac Drive Bot".into()),
            git_author_email: opt_str(obj, "git_author_email")?
                .unwrap_or_else(|| "forge-mac-bot@homelab.local".into()),
            git_ssh_command: opt_str(obj, "git_ssh_command")?,
            plan_commit_subdir: opt_str(obj, "plan_commit_subdir")?
                .unwrap_or_else(|| "docs/plans".into()),
            candidate_test_argv: req_str_array(obj, "candidate_test_argv")?,
            pull_request_verify_argv: opt_str_array(obj, "pull_request_verify_argv")?,
            git_timeout_secs: opt_u64(obj, "git_timeout_secs", 120)?,
            verify_timeout_secs: opt_u64(obj, "verify_timeout_secs", 900)?,
        };
        executor.validate()?;

        Ok(Self {
            dispatch_url,
            credential_file,
            jetstream_url,
            jetstream_credential_dir,
            lease_ttl_secs,
            pull_wait_ms,
            poll_when_idle,
            git_remote_url,
            deploy_key_path,
            executor,
        })
    }

    /// Build the typed startup hygiene specification for this worker configuration.
    pub fn hygiene_spec(&self) -> MacDriveHygieneSpec {
        MacDriveHygieneSpec {
            repo_mirror_dir: self.executor.repo_mirror_dir.clone(),
            git_binary: self.executor.git_binary.clone(),
            git_remote: self.executor.git_remote.clone(),
            expected_remote_url: self.git_remote_url.clone(),
            git_ssh_command: self.executor.git_ssh_command.clone(),
            deploy_key_path: self.deploy_key_path.clone(),
            git_timeout_secs: self.executor.git_timeout_secs,
        }
    }
}

fn valid_dispatch_url(url: &str) -> bool {
    let Ok(uri) = url.parse::<ureq::http::Uri>() else {
        return false;
    };
    let scheme_ok = matches!(uri.scheme_str(), Some("http" | "https"));
    scheme_ok
        && uri.host().is_some_and(|h| !h.is_empty())
        && uri.path() == "/forge/v1/dispatch"
        && uri.query().is_none()
}

fn req_str(obj: &Map<String, Value>, key: &str) -> Result<String, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("missing non-empty string field `{key}`"))
}

fn opt_str(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
        _ => Err(format!(
            "optional field `{key}` must be a non-empty string or null"
        )),
    }
}

fn opt_u64(obj: &Map<String, Value>, key: &str, default: u64) -> Result<u64, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| format!("field `{key}` must be an unsigned integer")),
    }
}

fn opt_bool(obj: &Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| format!("field `{key}` must be a boolean")),
    }
}

fn req_str_array(obj: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let items = obj
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing string array `{key}`"))?;
    parse_str_items(items, key)
}

fn opt_str_array(obj: &Map<String, Value>, key: &str) -> Result<Option<Vec<String>>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => parse_str_items(items, key).map(Some),
        _ => Err(format!(
            "optional field `{key}` must be a string array or null"
        )),
    }
}

fn parse_str_items(items: &[Value], key: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let s = item
            .as_str()
            .ok_or_else(|| format!("array `{key}` elements must be strings"))?;
        out.push(s.to_string());
    }
    Ok(out)
}
