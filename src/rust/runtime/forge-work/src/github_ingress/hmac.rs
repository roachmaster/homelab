//! Transport-bounded HMAC-SHA256 signing and constant-time verification for
//! `forge-github-observer`, `forge-github-ingress`, and `git.github.event.ingest@1`.
//!
//! Cryptographic RFC 2104 digesting and constant-time comparison delegate strictly
//! to the zero-I/O leaf [`forge_ci_common::hmac`], while transport byte caps stay
//! decoupled between outer GitHub webhooks (`256 KiB`) and inner `/forge/v1/dispatch`
//! frames (`16 KiB`).

use super::types::GitHubIngestError;
use forge_ci_common::hmac::{compute_hmac_sha256, verify_hmac_sha256, HmacError};

/// 16 KiB inner `/forge/v1/dispatch` body cap for `git.github.event.ingest@1`.
pub const MAX_GITHUB_INGEST_BYTES: usize = 16 * 1024;
/// 256 KiB outer raw GitHub `push` / `ping` webhook body cap at the edge adapter.
pub const MAX_GITHUB_WEBHOOK_BYTES: usize = 256 * 1024;
pub const SIGNATURE_HEADER: &str = "X-Hub-Signature-256";

/// Compute a canonical `sha256=<64-lowercase-hex>` HMAC-SHA256 header value.
pub fn compute_hmac_sha256_header(
    secret: &[u8],
    raw_body: &[u8],
) -> Result<String, GitHubIngestError> {
    compute_hmac_sha256(secret, raw_body).map_err(map_hmac_error)
}

/// Verify `X-Hub-Signature-256` in constant time over non-empty raw bytes up to `max_bytes`.
pub fn verify_hmac_sha256_bounded(
    secret: &[u8],
    raw_body: &[u8],
    signature_header: Option<&str>,
    max_bytes: usize,
) -> Result<(), GitHubIngestError> {
    if secret.is_empty() {
        return Err(GitHubIngestError::rejected(
            403,
            "invalid_secret",
            "HMAC secret must be non-empty",
        ));
    }
    if raw_body.is_empty() {
        return Err(GitHubIngestError::rejected(
            400,
            "invalid_request",
            "empty GitHub payload body",
        ));
    }
    if raw_body.len() > max_bytes {
        return Err(GitHubIngestError::rejected(
            413,
            "payload_too_large",
            format!("GitHub payload exceeds {max_bytes}-byte limit"),
        ));
    }
    verify_hmac_sha256(secret, raw_body, signature_header).map_err(map_hmac_error)
}

/// Verify `X-Hub-Signature-256` against the 16 KiB inner `/forge/v1/dispatch` cap.
pub fn verify_hmac_sha256_header(
    secret: &[u8],
    raw_body: &[u8],
    signature_header: Option<&str>,
) -> Result<(), GitHubIngestError> {
    verify_hmac_sha256_bounded(secret, raw_body, signature_header, MAX_GITHUB_INGEST_BYTES)
}

/// Verify `X-Hub-Signature-256` against the 256 KiB outer GitHub webhook cap.
pub fn verify_webhook_hmac_sha256_header(
    secret: &[u8],
    raw_body: &[u8],
    signature_header: Option<&str>,
) -> Result<(), GitHubIngestError> {
    verify_hmac_sha256_bounded(secret, raw_body, signature_header, MAX_GITHUB_WEBHOOK_BYTES)
}

fn map_hmac_error(error: HmacError) -> GitHubIngestError {
    match error {
        HmacError::EmptySecret => {
            GitHubIngestError::rejected(403, "invalid_secret", "HMAC secret must be non-empty")
        }
        HmacError::MissingSignature | HmacError::MalformedSignature => GitHubIngestError::rejected(
            403,
            "invalid_signature",
            "missing or malformed X-Hub-Signature-256 HMAC header",
        ),
        HmacError::SignatureMismatch => GitHubIngestError::rejected(
            403,
            "invalid_signature",
            "X-Hub-Signature-256 HMAC signature mismatch",
        ),
    }
}
