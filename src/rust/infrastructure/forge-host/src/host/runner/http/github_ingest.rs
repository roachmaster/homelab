//! Scoped front-door admission adapter for `POST /forge/v1/dispatch` with
//! `Forge-Destination: git.github.event.ingest` (`Forge-Contract-Version: 1`).
//!
//! Enforces canonical path, POST-only verb (`405` + `Allow: POST`), distinct
//! observer bearer credential, single `X-Hub-Signature-256` HMAC-SHA256
//! signature verification over the raw body bytes, 16 KiB body cap, strict
//! JSON parsing, and header/body variant agreement before reaching `PgKernelStore`.

use super::{
    constant_time_eq, dispatch_destination, header_values, load_scoped_token, parse_body,
    request_id, Request, Services, CANONICAL_DISPATCH,
};
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::github_ingress::{
    self, GitHubIngestDispatchPort, GitHubIngestService, GITHUB_EVENT_INGEST_DESTINATION,
    MAX_GITHUB_INGEST_BYTES, SIGNATURE_HEADER,
};
use forge_work::kernel::VisibilityBoundary;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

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
        let service = GitHubIngestService::new(
            config.owner,
            allowed_projects,
            allowed_repositories,
            store,
        )
        .map_err(|e| e.to_string())?;
        Ok(Self::with_service(Arc::new(service), token, hmac_secret))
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

/// Dispatch `git.github.event.ingest@1` strictly through `POST /forge/v1/dispatch`.
/// Returns `(status, json_body, optional_allow_header)`.
pub(super) fn dispatch(
    services: &Services,
    request: &Request,
    authorization: &[&str],
) -> (u16, Value, Option<&'static str>) {
    let Some(ingress) = &services.github_observer else {
        return (403, json!({"error": "denied"}), None);
    };
    if authorization.len() != 1
        || !constant_time_eq(authorization[0], &format!("Bearer {}", ingress.token))
    {
        return (403, json!({"error": "denied"}), None);
    }
    if request.path != CANONICAL_DISPATCH {
        return (404, json!({"error": "not_found"}), None);
    }
    if request.method != "POST" {
        return (
            405,
            json!({"error": "method_not_allowed"}),
            Some("POST"),
        );
    }
    if dispatch_destination(&request.headers).as_deref() != Ok(GITHUB_EVENT_INGEST_DESTINATION)
        || !request.body_headers_ok
    {
        return (400, json!({"error": "invalid_request"}), None);
    }
    let Some(req_id) = request_id(&request.headers) else {
        return (400, json!({"error": "invalid_request"}), None);
    };
    let signatures = header_values(&request.headers, SIGNATURE_HEADER);
    if signatures.len() != 1 {
        let (status, body) = github_ingress::failed(
            Some(&req_id),
            &github_ingress::GitHubIngestError::rejected(
                403,
                "invalid_signature",
                "exactly one X-Hub-Signature-256 HMAC header is required",
            ),
        );
        return (status, body, None);
    }
    if let Err(err) = github_ingress::verify_hmac_sha256_header(
        &ingress.hmac_secret,
        &request.body,
        Some(signatures[0]),
    ) {
        let (status, body) = github_ingress::failed(Some(&req_id), &err);
        return (status, body, None);
    }
    let Ok(body_json) = parse_body(&request.body, MAX_GITHUB_INGEST_BYTES) else {
        let (status, body) = github_ingress::failed(
            Some(&req_id),
            &github_ingress::GitHubIngestError::invalid("invalid or oversized JSON body"),
        );
        return (status, body, None);
    };
    let input = match github_ingress::decode(&req_id, &body_json) {
        Ok(input) => input,
        Err(err) => {
            let (status, body) = github_ingress::failed(Some(&req_id), &err);
            return (status, body, None);
        }
    };
    let (status, body) = match ingress.service.ingest(input) {
        Ok(accepted) => github_ingress::accepted_response(&accepted),
        Err(err) => github_ingress::failed(Some(&req_id), &err),
    };
    (status, body, None)
}
