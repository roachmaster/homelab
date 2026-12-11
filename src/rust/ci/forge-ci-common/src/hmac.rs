//! Pure RFC 2104 HMAC-SHA256 computation and constant-time signature verification
//! built over `sha2` (suitable for `X-Hub-Signature-256: sha256=<hex>` webhook ingress).

use sha2::{Digest, Sha256};
use std::error::Error;
use std::fmt;

/// Typed failure returned by [`compute_hmac_sha256`] and [`verify_hmac_sha256`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HmacError {
    EmptySecret,
    MissingSignature,
    MalformedSignature,
    SignatureMismatch,
}

impl HmacError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::EmptySecret => "invalid_secret",
            Self::MissingSignature => "missing_signature",
            Self::MalformedSignature => "malformed_signature",
            Self::SignatureMismatch => "invalid_signature",
        }
    }
}

impl fmt::Display for HmacError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptySecret => f.write_str("HMAC secret must be non-empty bytes"),
            Self::MissingSignature => f.write_str("missing sha256 webhook signature header"),
            Self::MalformedSignature => {
                f.write_str("expected sha256=<64 lowercase hexadecimal digits>")
            }
            Self::SignatureMismatch => f.write_str("HMAC-SHA256 signature verification failed"),
        }
    }
}

impl Error for HmacError {}

/// Compute the raw 32-byte RFC 2104 HMAC-SHA256 digest over `body` using `secret`.
pub fn hmac_sha256(secret: &[u8], body: &[u8]) -> [u8; 32] {
    let mut key = [0u8; 64];
    if secret.len() > 64 {
        let hashed = Sha256::digest(secret);
        key[..32].copy_from_slice(&hashed);
    } else {
        key[..secret.len()].copy_from_slice(secret);
    }
    let mut inner = Vec::with_capacity(64 + body.len());
    inner.extend(key.iter().map(|byte| byte ^ 0x36));
    inner.extend_from_slice(body);
    let inner_hash = Sha256::digest(&inner);

    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend(key.iter().map(|byte| byte ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    let digest = Sha256::digest(&outer);

    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Format an RFC 2104 HMAC-SHA256 signature header (`sha256=<64 lowercase hex>`).
pub fn compute_hmac_sha256(secret: &[u8], raw_body: &[u8]) -> Result<String, HmacError> {
    if secret.is_empty() {
        return Err(HmacError::EmptySecret);
    }
    let digest = hmac_sha256(secret, raw_body);
    let mut out = String::with_capacity(71);
    out.push_str("sha256=");
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

fn decode_lowercase_hex_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for (idx, slot) in out.iter_mut().enumerate() {
        let hi = match bytes[idx * 2] {
            b'0'..=b'9' => bytes[idx * 2] - b'0',
            b'a'..=b'f' => bytes[idx * 2] - b'a' + 10,
            _ => return None,
        };
        let lo = match bytes[idx * 2 + 1] {
            b'0'..=b'9' => bytes[idx * 2 + 1] - b'0',
            b'a'..=b'f' => bytes[idx * 2 + 1] - b'a' + 10,
            _ => return None,
        };
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

/// Verify a `sha256=<64 lowercase hex>` signature against `raw_body` in constant time.
///
/// Callers enforce transport body-size caps before invoking this pure function.
pub fn verify_hmac_sha256(
    secret: &[u8],
    raw_body: &[u8],
    signature_header: Option<&str>,
) -> Result<(), HmacError> {
    if secret.is_empty() {
        return Err(HmacError::EmptySecret);
    }
    let raw_sig = signature_header.ok_or(HmacError::MissingSignature)?.trim();
    let hex = raw_sig
        .strip_prefix("sha256=")
        .ok_or(HmacError::MalformedSignature)?;
    let supplied = decode_lowercase_hex_32(hex).ok_or(HmacError::MalformedSignature)?;
    let expected = hmac_sha256(secret, raw_body);

    let mut diff = 0u8;
    for (a, b) in supplied.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    if diff == 0 {
        Ok(())
    } else {
        Err(HmacError::SignatureMismatch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_vectors_match_and_verify_in_constant_time() {
        // RFC 4231 Test Case 1: 20-byte key 0x0b, data "Hi There"
        let key1 = [0x0bu8; 20];
        let sig1 = compute_hmac_sha256(&key1, b"Hi There").unwrap();
        assert_eq!(
            sig1,
            "sha256=b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        verify_hmac_sha256(&key1, b"Hi There", Some(&sig1)).unwrap();

        // RFC 4231 Test Case 2: key "Jefe", data "what do ya want for nothing?"
        let sig2 = compute_hmac_sha256(b"Jefe", b"what do ya want for nothing?").unwrap();
        assert_eq!(
            sig2,
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        verify_hmac_sha256(b"Jefe", b"what do ya want for nothing?", Some(&sig2)).unwrap();

        // RFC 4231 Test Case 6: 131-byte key (> 64-byte block size)
        let key6 = [0xaau8; 131];
        let data6 = b"Test Using Larger Than Block-Size Key - Hash Key First";
        let sig6 = compute_hmac_sha256(&key6, data6).unwrap();
        assert_eq!(
            sig6,
            "sha256=60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        verify_hmac_sha256(&key6, data6, Some(&sig6)).unwrap();
    }

    #[test]
    fn rejects_empty_secret_missing_header_malformed_hex_and_tampered_payloads() {
        assert_eq!(
            compute_hmac_sha256(b"", b"{}").unwrap_err(),
            HmacError::EmptySecret
        );
        assert_eq!(
            verify_hmac_sha256(b"", b"{}", Some("sha256=00")).unwrap_err(),
            HmacError::EmptySecret
        );
        assert_eq!(
            verify_hmac_sha256(b"secret", b"{}", None).unwrap_err(),
            HmacError::MissingSignature
        );
        for bad in [
            "abc",
            "sha1=b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
            "sha256=short",
            "sha256=B0344C61D8DB38535CA8AFCEAF0BF12B881DC200C9833DA726E9376C2E32CFF7",
            "sha256=zzzz4c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ] {
            assert_eq!(
                verify_hmac_sha256(b"secret", b"{}", Some(bad)).unwrap_err(),
                HmacError::MalformedSignature,
                "{bad}"
            );
        }

        let large_body = vec![b'x'; 64 * 1024];
        let sig = compute_hmac_sha256(b"github-webhook-secret", &large_body).unwrap();
        verify_hmac_sha256(b"github-webhook-secret", &large_body, Some(&sig)).unwrap();

        let mut tampered = large_body;
        tampered[32_000] ^= 0x01;
        assert_eq!(
            verify_hmac_sha256(b"github-webhook-secret", &tampered, Some(&sig)).unwrap_err(),
            HmacError::SignatureMismatch
        );
        assert!(!HmacError::SignatureMismatch.code().is_empty());
        assert!(!HmacError::SignatureMismatch.to_string().is_empty());
    }
}
