//! Constant-time HMAC-SHA256 signing and verification for `forge-github-observer`
//! and `git.github.event.ingest@1`, matching `forge-ci-common::codec::MAX_WEBHOOK_BYTES`.

use super::types::GitHubIngestError;
use sha2::{Digest, Sha256};

/// 16 KiB ingress body cap matching `forge-ci-common::codec::MAX_WEBHOOK_BYTES`.
pub const MAX_GITHUB_INGEST_BYTES: usize = 16 * 1024;
pub const SIGNATURE_HEADER: &str = "X-Hub-Signature-256";

fn hmac_sha256(secret: &[u8], body: &[u8]) -> [u8; 32] {
    let mut key = [0u8; 64];
    if secret.len() > 64 {
        let hashed = Sha256::digest(secret);
        key[..32].copy_from_slice(&hashed);
    } else {
        key[..secret.len()].copy_from_slice(secret);
    }
    let mut inner = Vec::with_capacity(64 + body.len());
    inner.extend(key.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(body);
    let inner_hash = Sha256::digest(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend(key.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    let digest = Sha256::digest(&outer);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Compute a canonical `sha256=<64-lowercase-hex>` HMAC-SHA256 header value.
pub fn compute_hmac_sha256_header(
    secret: &[u8],
    raw_body: &[u8],
) -> Result<String, GitHubIngestError> {
    if secret.is_empty() {
        return Err(GitHubIngestError::rejected(
            403,
            "invalid_secret",
            "HMAC secret must be non-empty",
        ));
    }
    let digest = hmac_sha256(secret, raw_body);
    let mut out = String::with_capacity(71);
    out.push_str("sha256=");
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

/// Verify `X-Hub-Signature-256` in constant time over bounded non-empty raw bytes.
pub fn verify_hmac_sha256_header(
    secret: &[u8],
    raw_body: &[u8],
    signature_header: Option<&str>,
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
            "empty GitHub ingest body",
        ));
    }
    if raw_body.len() > MAX_GITHUB_INGEST_BYTES {
        return Err(GitHubIngestError::rejected(
            413,
            "payload_too_large",
            "GitHub ingest body exceeds 16 KiB limit",
        ));
    }
    let header = signature_header.unwrap_or_default();
    let hex_part = header.strip_prefix("sha256=").unwrap_or_default();
    if hex_part.len() != 64
        || !hex_part
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(GitHubIngestError::rejected(
            403,
            "invalid_signature",
            "missing or malformed X-Hub-Signature-256 HMAC header",
        ));
    }
    let expected = compute_hmac_sha256_header(secret, raw_body)?;
    let mut diff = 0u8;
    for (a, b) in expected.bytes().zip(header.bytes()) {
        diff |= a ^ b;
    }
    if diff != 0 || expected.len() != header.len() {
        return Err(GitHubIngestError::rejected(
            403,
            "invalid_signature",
            "X-Hub-Signature-256 HMAC signature mismatch",
        ));
    }
    Ok(())
}
