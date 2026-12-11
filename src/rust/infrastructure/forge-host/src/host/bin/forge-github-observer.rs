//! Outbound ETag-polling GitHub ref observer (`forge-github-observer`).
//!
//! Polls GitHub's `/repos/<owner>/<repo>/git/matching-refs/heads` API with
//! `If-None-Match` (`ETag`) so `304 Not Modified` consumes zero GitHub API
//! quota, and emits HMAC-signed `git.github.event.ingest@1` events strictly
//! through `POST /forge/v1/dispatch`. Exposes zero inbound HTTP listeners.

use forge_core::io_client::IoClient;
use forge_work::github_ingress::{
    FrontDoorRequest, FrontDoorResponse, GitHubApiRequest, GitHubApiResponse, GitHubObserver,
    GitHubObserverConfig,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::env;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

struct UreqGitHubApiClient {
    base_url: String,
    token: Option<String>,
    agent: ureq::Agent,
}

impl UreqGitHubApiClient {
    fn new(base_url: String, token: Option<String>) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        Self {
            base_url,
            token,
            agent,
        }
    }
}

impl IoClient for UreqGitHubApiClient {
    type Request = GitHubApiRequest;
    type Response = GitHubApiResponse;
    type Error = String;

    fn execute(&self, request: GitHubApiRequest) -> Result<GitHubApiResponse, String> {
        let GitHubApiRequest::PollRefs { repository, etag } = request;
        let url = format!(
            "{}/repos/{repository}/git/matching-refs/heads",
            self.base_url.trim_end_matches('/')
        );
        let mut req = self
            .agent
            .get(&url)
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "forge-github-observer/1");
        if let Some(tok) = &self.token {
            req = req.header("Authorization", format!("Bearer {tok}"));
        }
        if let Some(tag) = etag {
            req = req.header("If-None-Match", tag);
        }
        let mut response = req
            .call()
            .map_err(|e| format!("github API poll failed: {e}"))?;
        let status = response.status().as_u16();
        if status == 304 {
            return Ok(GitHubApiResponse::NotModified);
        }
        if status != 200 {
            return Err(format!("github API returned HTTP {status}"));
        }
        let next_etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|e| format!("failed reading github refs body: {e}"))?;
        let parsed: Value =
            serde_json::from_slice(&body).map_err(|e| format!("invalid github refs JSON: {e}"))?;
        let items = parsed
            .as_array()
            .ok_or_else(|| "expected JSON array from github refs API".to_owned())?;
        let mut refs = BTreeMap::new();
        for item in items {
            let Some(name) = item.get("ref").and_then(Value::as_str) else {
                continue;
            };
            let Some(sha) = item.pointer("/object/sha").and_then(Value::as_str) else {
                continue;
            };
            refs.insert(name.to_owned(), sha.to_ascii_lowercase());
        }
        Ok(GitHubApiResponse::Refs {
            etag: next_etag,
            refs,
        })
    }
}

struct UreqFrontDoorClient {
    base_url: String,
    agent: ureq::Agent,
}

impl UreqFrontDoorClient {
    fn new(base_url: String) -> Self {
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .into();
        Self { base_url, agent }
    }
}

impl IoClient for UreqFrontDoorClient {
    type Request = FrontDoorRequest;
    type Response = FrontDoorResponse;
    type Error = String;

    fn execute(&self, request: FrontDoorRequest) -> Result<FrontDoorResponse, String> {
        let url = format!("{}{}", self.base_url.trim_end_matches('/'), request.path);
        let mut req = self.agent.post(&url);
        for (name, value) in &request.headers {
            req = req.header(name.as_str(), value.as_str());
        }
        let mut response = req
            .send(request.body.as_slice())
            .map_err(|e| format!("front door dispatch failed: {e}"))?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_vec()
            .map_err(|e| format!("front door response read failed: {e}"))?;
        Ok(FrontDoorResponse { status, body })
    }
}

fn read_secret_file(path: &str) -> Result<String, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read credential file `{path}`: {e}"))?;
    let trimmed = raw.trim().to_owned();
    if trimmed.is_empty() {
        return Err(format!("credential file `{path}` is empty"));
    }
    Ok(trimmed)
}

fn run() -> Result<(), String> {
    let repository =
        env::var("FORGE_GITHUB_REPOSITORY").unwrap_or_else(|_| "roachmaster/homelab".into());
    let project_alias = env::var("FORGE_PROJECT_ALIAS").unwrap_or_else(|_| "homelab".into());
    let github_api_url =
        env::var("FORGE_GITHUB_API_URL").unwrap_or_else(|_| "https://api.github.com".into());
    let front_door_url = env::var("FORGE_DISPATCH_BASE_URL")
        .map_err(|_| "missing FORGE_DISPATCH_BASE_URL".to_owned())?;
    let bearer_file = env::var("FORGE_OBSERVER_TOKEN_FILE")
        .map_err(|_| "missing FORGE_OBSERVER_TOKEN_FILE".to_owned())?;
    let hmac_file = env::var("FORGE_OBSERVER_HMAC_FILE")
        .map_err(|_| "missing FORGE_OBSERVER_HMAC_FILE".to_owned())?;
    let poll_secs: u64 = env::var("FORGE_POLL_INTERVAL_SECS")
        .unwrap_or_else(|_| "5".into())
        .parse()
        .map_err(|_| "invalid FORGE_POLL_INTERVAL_SECS".to_owned())?;
    if !(1..=300).contains(&poll_secs) {
        return Err("FORGE_POLL_INTERVAL_SECS must be 1..=300".into());
    }
    let github_token = match env::var("FORGE_GITHUB_TOKEN_FILE") {
        Ok(path) => Some(read_secret_file(&path)?),
        Err(_) => None,
    };

    let bearer_token = read_secret_file(&bearer_file)?;
    let hmac_secret = read_secret_file(&hmac_file)?.into_bytes();

    let mut observer = GitHubObserver::new(
        GitHubObserverConfig {
            repository,
            project_alias,
            bearer_token,
            hmac_secret,
            emit_initial_baseline: false,
        },
        UreqGitHubApiClient::new(github_api_url, github_token),
        UreqFrontDoorClient::new(front_door_url),
    )
    .map_err(|e| e.to_string())?;

    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    ctrlc::set_handler(move || stop_flag.store(true, Ordering::SeqCst))
        .map_err(|_| "failed to install shutdown handler".to_owned())?;

    if let Ok(ready_path) = env::var("FORGE_OBSERVER_READY_FILE") {
        let trimmed = ready_path.trim();
        if !trimmed.is_empty() {
            std::fs::write(trimmed, b"ready\n")
                .map_err(|e| format!("cannot write observer readiness file `{trimmed}`: {e}"))?;
        }
    }

    let once = env::args().any(|arg| arg == "--once");
    loop {
        match observer.poll_once() {
            Ok(outcome) => {
                if outcome.emitted > 0 {
                    eprintln!(
                        "forge-github-observer: emitted={} observed_refs={} not_modified={}",
                        outcome.emitted, outcome.observed_refs, outcome.not_modified
                    );
                }
            }
            Err(err) => eprintln!("forge-github-observer: poll error: {err}"),
        }
        if once || stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(poll_secs));
    }
}

fn main() -> ExitCode {
    if env::args().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: forge-github-observer [--once]\n\
             Polls GitHub refs with ETag If-None-Match and emits HMAC-signed\n\
             git.github.event.ingest@1 events through POST /forge/v1/dispatch."
        );
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("forge-github-observer: {err}");
            ExitCode::FAILURE
        }
    }
}
