//! Scoped front-door admission adapter for `POST /forge/v1/dispatch` with
//! `Forge-Destination: git.github.event.ingest` (`Forge-Contract-Version: 1`).
//!
//! Dispatches strictly through the frozen `forge_work::github_ingress::GitHubIngestBridge`
//! after enforcing distinct scoped bearer auth (`github-observer` and/or edge-isolated
//! `github-ingress`), canonical `/forge/v1/dispatch` path, POST-only verb (`405` +
//! `Allow: POST`), single `X-Hub-Signature-256` HMAC-SHA256 verification against that
//! exact caller's paired HMAC secret, 16 KiB body cap, strict JSON parsing, and
//! header/body variant agreement.

use super::{
    constant_time_eq, dispatch_destination, header_values, load_scoped_token, parse_body, Headers,
};
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::github_ingress::{
    self, dispatch_via_bridge, github_ingress_bridge, GitHubIngestBridge, GitHubIngestContext,
    GitHubIngestDispatchPort, GitHubIngestService, MAX_GITHUB_INGEST_BYTES, SIGNATURE_HEADER,
};
use forge_work::kernel::VisibilityBoundary;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

thread_local! {
    static GITHUB_INGEST_BRIDGE: GitHubIngestBridge =
        github_ingress_bridge().expect("static git.github.event.ingest@1 route registration");
}

struct ScopedHmacCaller {
    token: String,
    hmac_secret: Vec<u8>,
}

pub struct GitHubObserverIngress {
    service: Arc<dyn GitHubIngestDispatchPort>,
    callers: Vec<ScopedHmacCaller>,
}

impl GitHubObserverIngress {
    pub fn with_service(
        service: Arc<dyn GitHubIngestDispatchPort>,
        token: String,
        hmac_secret: Vec<u8>,
    ) -> Self {
        Self::with_service_callers(service, vec![(token, hmac_secret)])
    }

    pub fn with_service_callers(
        service: Arc<dyn GitHubIngestDispatchPort>,
        callers: Vec<(String, Vec<u8>)>,
    ) -> Self {
        // Validate and freeze the static route table on construction as well as
        // caching it per worker thread (forge_core::bridge::Bridge is !Send).
        let _ =
            github_ingress_bridge().expect("static git.github.event.ingest@1 route registration");
        let callers = callers
            .into_iter()
            .map(|(token, hmac_secret)| ScopedHmacCaller { token, hmac_secret })
            .collect();
        Self { service, callers }
    }

    pub fn for_postgres(
        config: PgConfig,
        allowed_projects: BTreeSet<String>,
        allowed_repositories: BTreeSet<String>,
        token: String,
        hmac_secret: Vec<u8>,
    ) -> Result<Self, String> {
        Self::for_postgres_callers(
            config,
            allowed_projects,
            allowed_repositories,
            vec![(token, hmac_secret)],
        )
    }

    pub fn for_postgres_callers(
        config: PgConfig,
        allowed_projects: BTreeSet<String>,
        allowed_repositories: BTreeSet<String>,
        callers: Vec<(String, Vec<u8>)>,
    ) -> Result<Self, String> {
        if callers.is_empty() {
            return Err("GitHubObserverIngress requires at least one scoped caller".into());
        }
        let store = PgKernelStore::new(config.clone(), VisibilityBoundary::Internal);
        let service =
            GitHubIngestService::new(config.owner, allowed_projects, allowed_repositories, store)
                .map_err(|e| e.to_string())?;
        Ok(Self::with_service_callers(Arc::new(service), callers))
    }

    fn matching_hmac_secret<'a>(&'a self, authorization: &[&str]) -> Option<&'a [u8]> {
        if authorization.len() != 1 {
            return None;
        }
        let presented = authorization[0];
        let mut matched: Option<&'a [u8]> = None;
        for caller in &self.callers {
            let expected = format!("Bearer {}", caller.token);
            if constant_time_eq(presented, &expected) {
                matched = Some(caller.hmac_secret.as_slice());
            }
        }
        matched
    }

    pub(super) fn matches_bearer(&self, authorization: &[&str]) -> bool {
        self.matching_hmac_secret(authorization).is_some()
    }
}

fn load_paired_hmac_credentials(
    env: &HashMap<String, String>,
    token_file: &str,
    hmac_file: &str,
    label: &str,
    reserved: &[Option<&str>],
) -> Result<Option<(String, Vec<u8>)>, String> {
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    let token = load_scoped_token(env, token_file, &reserved)?;
    let directory = env
        .get("CREDENTIALS_DIRECTORY")
        .ok_or("CREDENTIALS_DIRECTORY is not set")?;
    let hmac_path = std::path::Path::new(directory).join(hmac_file);
    let hmac_raw = match std::fs::read_to_string(hmac_path) {
        Ok(raw) => Some(raw.trim().as_bytes().to_vec()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err(format!("Unable to read {label} HMAC credential")),
    };
    match (token, hmac_raw) {
        (None, None) => Ok(None),
        (Some(tok), Some(secret)) if (16..=256).contains(&secret.len()) => Ok(Some((tok, secret))),
        _ => Err(format!("Invalid or incomplete {label} credentials")),
    }
}

/// Load independent `github-observer.token` and `github-observer.hmac` credentials.
/// Returns `Ok(None)` when neither file exists; fails closed if only one exists
/// or if the bearer token collides with any reserved runner credential.
pub fn load_github_observer_credentials(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<(String, Vec<u8>)>, String> {
    load_paired_hmac_credentials(
        env,
        "github-observer.token",
        "github-observer.hmac",
        "github-observer",
        reserved,
    )
}

/// Load independent edge-only `github-ingress.token` and `github-ingress.hmac`
/// credentials for `forge-github-ingress`, disjoint from `github-observer` and all
/// other runner tokens.
pub fn load_github_ingress_credentials(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<(String, Vec<u8>)>, String> {
    load_paired_hmac_credentials(
        env,
        "github-ingress.token",
        "github-ingress.hmac",
        "github-ingress",
        reserved,
    )
}

/// Dispatch `git.github.event.ingest@1` through the shared runner front-door
/// router and frozen `GitHubIngestBridge`.
pub(super) fn dispatch_registered(
    ingress: &GitHubObserverIngress,
    headers: &Headers,
    raw_body: &[u8],
    body_headers_ok: bool,
    correlation: &str,
) -> (u16, Value) {
    let authorization = header_values(headers, "Authorization");
    let Some(caller_hmac) = ingress.matching_hmac_secret(&authorization) else {
        return github_ingress::failed(
            Some(correlation),
            &github_ingress::GitHubIngestError::rejected(
                403,
                "denied",
                "unrecognized GitHub ingress caller credential",
            ),
        );
    };
    let Ok(destination) = dispatch_destination(headers) else {
        return github_ingress::failed(
            Some(correlation),
            &github_ingress::GitHubIngestError::invalid("invalid Forge dispatch headers"),
        );
    };
    if !body_headers_ok {
        return github_ingress::failed(
            Some(correlation),
            &github_ingress::GitHubIngestError::invalid("invalid Content-Type or Content-Length"),
        );
    };
    let signatures = header_values(headers, SIGNATURE_HEADER);
    if signatures.len() != 1 {
        return github_ingress::failed(
            Some(correlation),
            &github_ingress::GitHubIngestError::rejected(
                403,
                "invalid_signature",
                "exactly one X-Hub-Signature-256 HMAC header is required",
            ),
        );
    }
    if let Err(err) =
        github_ingress::verify_hmac_sha256_header(caller_hmac, raw_body, Some(signatures[0]))
    {
        return github_ingress::failed(Some(correlation), &err);
    }
    let Ok(body_json) = parse_body(raw_body, MAX_GITHUB_INGEST_BYTES) else {
        return github_ingress::failed(
            Some(correlation),
            &github_ingress::GitHubIngestError::invalid("invalid or oversized JSON body"),
        );
    };
    let input = match github_ingress::decode(correlation, &body_json) {
        Ok(input) => input,
        Err(err) => return github_ingress::failed(Some(correlation), &err),
    };
    let context = GitHubIngestContext::new(Arc::clone(&ingress.service), true, true);
    let outcome = GITHUB_INGEST_BRIDGE
        .with(|bridge| dispatch_via_bridge(bridge, &destination, correlation, input, &context));
    match outcome {
        Ok(accepted) => github_ingress::accepted_response(&accepted),
        Err(err) => github_ingress::failed(Some(correlation), &err),
    }
}
