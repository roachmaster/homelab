//! Artifact digests and signed preview links.

use sha2::{Digest, Sha256};

use super::limits::LINK_SECONDS;

pub fn sha256_hex(raw: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw);
    format!("{:x}", hasher.finalize())
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let mut hasher = Sha256::new();
        hasher.update(key);
        block[..32].copy_from_slice(&hasher.finalize());
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let inner_digest = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner_digest);
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer.finalize());
    out
}

pub fn sign(secret: &[u8], digest: &str, now: Option<i64>) -> String {
    let now = now.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0)
    });
    let expires = now + LINK_SECONDS;
    let mac = hmac_sha256(secret, format!("{digest}/{expires}").as_bytes());
    format!("{expires}.{}", hex_encode(&mac))
}

pub fn valid_signature(secret: &[u8], digest: &str, token: &str, now: Option<i64>) -> bool {
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return false;
    }
    let Some((expires_text, mac_text)) = token.split_once('.') else {
        return false;
    };
    if expires_text.is_empty()
        || expires_text.len() > 12
        || !expires_text.bytes().all(|byte| byte.is_ascii_digit())
        || mac_text.len() != 64
        || !mac_text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return false;
    }
    let Ok(expires) = expires_text.parse::<i64>() else {
        return false;
    };
    let now = now.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0)
    });
    if !(now <= expires && expires <= now + LINK_SECONDS) {
        return false;
    }
    let expected = hmac_sha256(secret, format!("{digest}/{expires}").as_bytes());
    constant_time_eq(&hex_encode(&expected), mac_text)
}

fn hex_encode(raw: &[u8]) -> String {
    raw.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}
