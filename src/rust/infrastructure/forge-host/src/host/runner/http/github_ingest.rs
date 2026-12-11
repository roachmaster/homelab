//! Scoped front-door admission adapter for `POST /forge/v1/dispatch` with
//! `Forge-Destination: git.github.event.ingest` (`Forge-Contract-Version: 1`).
//!
//! Dispatches strictly through the frozen `forge_work::github_ingress::GitHubIngestBridge`
//! after enforcing distinct observer bearer auth, canonical `/forge/v1/dispatch` path,
//! POST-only verb (`405` + `Allow: POST`), single `X-Hub-Signature-256` HMAC-SHA256
//! signature verification over the raw body bytes, 16 KiB body cap, strict JSON parsing,
//! and header/body variant agreement.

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

pub struct GitHubObserverIngress {
    service: Arc<dyn GitHubIngestDispatchPort>,
    token: String,
    hmac_secret: Vec<u8>,
}

impl GitHubObserverIngress {
    pub fn with_service(
        service: Arc<dyn GitHubIngestDispatchPort>,
        token: String,
        hmac_secret: Vec<u8>,
    ) -> Self {
        // Validate and freeze the static route table on construction as well as
        // caching it per worker thread (forge_core::bridge::Bridge is !Send).
        let _ =
            github_ingress_bridge().expect("static git.github.event.ingest@1 route registration");
        Self {
            service,
            token,
            hmac_secret,
        }
    }

    pub fn for_postgres(
        config: PgConfig,
        allowed_projects: BTreeSet<String>,
        allowed_repositories: BTreeSet<String>,
        token: String,
        hmac_secret: Vec<u8>,
    ) -> Result<Self, String> {
        let store = PgKernelStore::new(config.clone(), VisibilityBoundary::Internal);
        let service =
            GitHubIngestService::new(config.owner, allowed_projects, allowed_repositories, store)
                .map_err(|e| e.to_string())?;
        Ok(Self::with_service(Arc::new(service), token, hmac_secret))
    }

    pub(super) fn matches_bearer(&self, authorization: &[&str]) -> bool {
        authorization.len() == 1
            && constant_time_eq(authorization[0], &format!("Bearer {}", self.token))
    }
}

/// Load independent `github-observer.token` and `github-observer.hmac` credentials.
/// Returns `Ok(None)` when neither file exists; fails closed if only one exists
/// or if the bearer token collides with any reserved runner credential.
pub fn load_github_observer_credentials(
    env: &HashMap<String, String>,
    reserved: &[Option<&str>],
) -> Result<Option<(String, Vec<u8>)>, String> {
    let reserved: Vec<&str> = reserved.iter().flatten().copied().collect();
    let token = load_scoped_token(env, "github-observer.token", &reserved)?;
    let directory = env
        .get("CREDENTIALS_DIRECTORY")
        .ok_or("CREDENTIALS_DIRECTORY is not set")?;
    let hmac_path = std::path::Path::new(directory).join("github-observer.hmac");
    let hmac_raw = match std::fs::read_to_string(hmac_path) {
        Ok(raw) => Some(raw.trim().as_bytes().to_vec()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Err("Unable to read github-observer HMAC credential".into()),
    };
    match (token, hmac_raw) {
        (None, None) => Ok(None),
        (Some(tok), Some(secret)) if secret.len() >= 16 && secret.len() <= 256 => {
            Ok(Some((tok, secret)))
        }
        _ => Err("Invalid or incomplete github-observer credentials".into()),
    }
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
    }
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
        github_ingress::verify_hmac_sha256_header(&ingress.hmac_secret, raw_body, Some(signatures[0]))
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
