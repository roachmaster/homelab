//! Strict JSON configuration and edge-credential loading for `forge-github-ingress`.

use forge_ci_common::strict_json::strict_parse;
use forge_work::github_ingress::{GitHubWebhookConfig, DEFAULT_WEBHOOK_REPLAY_CAPACITY};
use serde_json::Value;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

const MAX_CONFIG_BYTES: usize = 64 * 1024;
const DEFAULT_DISPATCH_TIMEOUT_SECS: u64 = 10;

/// Validated startup configuration for [`super::GitHubIngressHttpServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubIngressHttpConfig {
    pub bind_addr: SocketAddr,
    pub dispatch_base_url: String,
    pub repositories: BTreeMap<String, String>,
    pub webhook_hmac_file: PathBuf,
    pub dispatch_token_file: PathBuf,
    pub dispatch_hmac_file: PathBuf,
    pub replay_capacity: usize,
    pub dispatch_timeout_secs: u64,
}

impl GitHubIngressHttpConfig {
    /// Parse and validate config bytes without reading secret files or opening sockets.
    pub fn from_json_bytes(raw: &[u8]) -> Result<Self, String> {
        if raw.is_empty() || raw.len() > MAX_CONFIG_BYTES {
            return Err("github-ingress config is empty or exceeds 64 KiB".into());
        }
        let value = strict_parse(raw).map_err(|e| format!("invalid strict-JSON config: {e}"))?;
        let obj = value
            .as_object()
            .ok_or_else(|| "github-ingress config root must be a JSON object".to_owned())?;
        for key in obj.keys() {
            if !matches!(
                key.as_str(),
                "bind_addr"
                    | "dispatch_base_url"
                    | "repositories"
                    | "webhook_hmac_file"
                    | "dispatch_token_file"
                    | "dispatch_hmac_file"
                    | "replay_capacity"
                    | "dispatch_timeout_secs"
            ) {
                return Err(format!("unknown github-ingress config field `{key}`"));
            }
        }
        let bind_raw = required_str(obj, "bind_addr")?;
        let bind_addr: SocketAddr = bind_raw
            .parse()
            .map_err(|e| format!("invalid bind_addr `{bind_raw}`: {e}"))?;
        if bind_addr.port() == 0 {
            return Err("bind_addr port must be non-zero in static config".into());
        }
        let dispatch_base_url = required_str(obj, "dispatch_base_url")?.to_owned();
        let repos_obj = obj
            .get("repositories")
            .and_then(Value::as_object)
            .ok_or_else(|| "`repositories` must be a JSON object".to_owned())?;
        let mut repositories = BTreeMap::new();
        for (repo, alias_val) in repos_obj {
            let alias = alias_val
                .as_str()
                .ok_or_else(|| format!("project alias for `{repo}` must be a string"))?;
            repositories.insert(repo.clone(), alias.to_owned());
        }
        let webhook_hmac_file = PathBuf::from(required_str(obj, "webhook_hmac_file")?);
        let dispatch_token_file = PathBuf::from(required_str(obj, "dispatch_token_file")?);
        let dispatch_hmac_file = PathBuf::from(required_str(obj, "dispatch_hmac_file")?);
        let replay_capacity = match obj.get("replay_capacity") {
            None => DEFAULT_WEBHOOK_REPLAY_CAPACITY,
            Some(v) => usize::try_from(
                v.as_u64()
                    .ok_or_else(|| "`replay_capacity` must be an unsigned integer".to_owned())?,
            )
            .map_err(|_| "`replay_capacity` overflows usize".to_owned())?,
        };
        let dispatch_timeout_secs = match obj.get("dispatch_timeout_secs") {
            None => DEFAULT_DISPATCH_TIMEOUT_SECS,
            Some(v) => v
                .as_u64()
                .ok_or_else(|| "`dispatch_timeout_secs` must be an unsigned integer".to_owned())?,
        };

        Self::validate_fields(
            bind_addr,
            dispatch_base_url,
            repositories,
            webhook_hmac_file,
            dispatch_token_file,
            dispatch_hmac_file,
            replay_capacity,
            dispatch_timeout_secs,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn validate_fields(
        bind_addr: SocketAddr,
        dispatch_base_url: String,
        repositories: BTreeMap<String, String>,
        webhook_hmac_file: PathBuf,
        dispatch_token_file: PathBuf,
        dispatch_hmac_file: PathBuf,
        replay_capacity: usize,
        dispatch_timeout_secs: u64,
    ) -> Result<Self, String> {
        let url = dispatch_base_url.trim().trim_end_matches('/').to_owned();
        if !(url.starts_with("http://") || url.starts_with("https://"))
            || url.contains('?')
            || url.contains('#')
        {
            return Err("dispatch_base_url must be a clean http(s):// origin".into());
        }
        if !(1..=60).contains(&dispatch_timeout_secs) {
            return Err("dispatch_timeout_secs must be 1..=60".into());
        }
        for (label, path) in [
            ("webhook_hmac_file", &webhook_hmac_file),
            ("dispatch_token_file", &dispatch_token_file),
            ("dispatch_hmac_file", &dispatch_hmac_file),
        ] {
            if !path.is_absolute() {
                return Err(format!("{label} must be an absolute file path"));
            }
        }
        if webhook_hmac_file == dispatch_token_file
            || webhook_hmac_file == dispatch_hmac_file
            || dispatch_token_file == dispatch_hmac_file
        {
            return Err(
                "webhook_hmac_file, dispatch_token_file, and dispatch_hmac_file must be distinct"
                    .into(),
            );
        }
        // Validate repository table and replay_capacity via placeholder credentials.
        let probe = GitHubWebhookConfig {
            allowed_repositories: repositories.clone(),
            webhook_hmac_secret: vec![b'x'; 32],
            dispatch_bearer_token: "0".repeat(64),
            dispatch_hmac_secret: vec![b'y'; 32],
            replay_capacity,
        };
        probe.validate().map_err(|e| e.to_string())?;

        Ok(Self {
            bind_addr,
            dispatch_base_url: url,
            repositories,
            webhook_hmac_file,
            dispatch_token_file,
            dispatch_hmac_file,
            replay_capacity,
            dispatch_timeout_secs,
        })
    }

    /// Read edge-only credentials from disk and build [`GitHubWebhookConfig`].
    pub fn load_webhook_config(&self) -> Result<GitHubWebhookConfig, String> {
        let webhook_hmac = read_secret_trimmed(&self.webhook_hmac_file, "webhook_hmac_file")?;
        let dispatch_token =
            read_secret_trimmed(&self.dispatch_token_file, "dispatch_token_file")?;
        let dispatch_hmac = read_secret_trimmed(&self.dispatch_hmac_file, "dispatch_hmac_file")?;
        if !(32..=128).contains(&dispatch_token.len())
            || !dispatch_token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("dispatch_token_file must contain 32..=128 ASCII hex characters".into());
        }
        if constant_time_eq(webhook_hmac.as_bytes(), dispatch_token.as_bytes())
            || constant_time_eq(dispatch_hmac.as_bytes(), dispatch_token.as_bytes())
        {
            return Err(
                "github-ingress token must not match webhook or dispatch HMAC secrets".into(),
            );
        }
        let cfg = GitHubWebhookConfig {
            allowed_repositories: self.repositories.clone(),
            webhook_hmac_secret: webhook_hmac.into_bytes(),
            dispatch_bearer_token: dispatch_token,
            dispatch_hmac_secret: dispatch_hmac.into_bytes(),
            replay_capacity: self.replay_capacity,
        };
        cfg.validate().map_err(|e| e.to_string())?;
        Ok(cfg)
    }
}

fn required_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a str, String> {
    obj.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing or non-string `{field}` in github-ingress config"))
}

fn read_secret_trimmed(path: &Path, label: &str) -> Result<String, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {label} `{}`: {e}", path.display()))?;
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() {
        return Err(format!("{label} `{}` is empty", path.display()));
    }
    Ok(trimmed)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}
