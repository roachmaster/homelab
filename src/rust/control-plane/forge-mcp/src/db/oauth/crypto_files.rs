//! Minimal OAuth 2.1 authorization server (mcp_oauth.py):
//! Authorization Code + PKCE (S256 only) with pre-registered
//! confidential clients, rotating refresh tokens with reuse
//! detection, RFC 7009 revocation and a single-operator password
//! login. Secrets at rest are hashed: client secrets, codes and
//! tokens with SHA-256; the operator password with scrypt
//! (hand-rolled: PBKDF2-HMAC-SHA256 + ROMix/Salsa20/8).

use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;

use serde_json::Value;

use crate::db::util::{constant_time_eq, hmac_sha256, sha256};

use super::{OAuthFileError, SUPPORTED_SCOPES};

const FILE_VERSION: i64 = 1;
const SCRYPT_N: u32 = 32_768;
const SCRYPT_R: u32 = 8;
const SCRYPT_P: u32 = 1;
const SCRYPT_MAXMEM: usize = 64 * 1024 * 1024;

pub fn s256(verifier: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha256(verifier.as_bytes()))
}

pub(super) fn split_url(uri: &str) -> Option<(String, String, String)> {
    // (scheme, netloc, path) for an absolute URI, fragment excluded.
    let (scheme, rest) = uri.split_once("://")?;
    let netloc_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let netloc = &rest[..netloc_end];
    let after = &rest[netloc_end..];
    let path = after.split('?').next().unwrap_or_default();
    Some((scheme.to_string(), netloc.to_string(), path.to_string()))
}

/// redirect_uri_allowed(): exact prefix match on a parsed
/// absolute https URL. No open redirect.
pub fn redirect_uri_allowed(uri: &str, prefixes: &[String]) -> bool {
    if uri.len() > 2048 {
        return false;
    }
    if uri.chars().any(|c| (c as u32) < 0x21 || (c as u32) > 0x7e)
        || uri.contains('\\')
        || uri.contains('#')
    {
        return false;
    }
    let Some((scheme, netloc, path)) = split_url(uri) else {
        return false;
    };
    if scheme != "https" || netloc.contains(':') || netloc.contains('@') {
        return false;
    }
    if path
        .split('/')
        .any(|segment| segment == "." || segment == "..")
        || path.to_lowercase().contains("%2e")
        || path.to_lowercase().contains("%2f")
    {
        return false;
    }
    for prefix in prefixes {
        let Some((_, expected_netloc, expected_path)) = split_url(prefix) else {
            continue;
        };
        if uri.starts_with(prefix.as_str())
            && path.len() > expected_path.len()
            && netloc == expected_netloc
            && path.starts_with(&expected_path)
        {
            return true;
        }
    }
    false
}

type Signature = (u64, u64, i64, u64);

pub fn read_private_json(
    path: &std::path::Path,
    label: &str,
) -> Result<(Value, Signature), OAuthFileError> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        // O_NOFOLLOW | O_CLOEXEC
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_CLOEXEC)
        .open(path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                OAuthFileError(format!("{label} {} does not exist", path.display()))
            } else {
                OAuthFileError(format!(
                    "{label} {} cannot be opened: {error}",
                    path.display()
                ))
            }
        })?;
    let info = file
        .metadata()
        .map_err(|error| OAuthFileError(format!("{label} cannot be stat'ed: {error}")))?;
    if !info.is_file() {
        return Err(OAuthFileError(format!("{label} is not a regular file")));
    }
    if info.mode() & 0o026 != 0 {
        return Err(OAuthFileError(format!(
            "{label} must not be group-writable or world-accessible"
        )));
    }
    let mut raw = Vec::new();
    file.take(1024 * 1024 + 1)
        .read_to_end(&mut raw)
        .map_err(|error| OAuthFileError(format!("{label} cannot be read: {error}")))?;
    if raw.len() > 1024 * 1024 {
        return Err(OAuthFileError(format!("{label} is too large")));
    }
    let data: Value = serde_json::from_slice(&raw)
        .map_err(|_| OAuthFileError(format!("{label} is not valid JSON")))?;
    if !data.is_object() || data.get("version").and_then(Value::as_i64) != Some(FILE_VERSION) {
        return Err(OAuthFileError(format!("{label} has an unsupported layout")));
    }
    Ok((
        data,
        (info.dev(), info.ino(), info.mtime_nsec(), info.size()),
    ))
}

fn is_client_id(text: &str) -> bool {
    text.strip_prefix("hmcpc_").is_some_and(|id| {
        id.len() == 16
            && id
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    })
}

fn is_secret_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub fn validate_clients(data: &Value) -> Result<Value, OAuthFileError> {
    let error = |message: String| OAuthFileError(message);
    let Some(clients) = data.get("clients").and_then(Value::as_array) else {
        return Err(error("clients file has no clients list".to_string()));
    };
    let mut seen = std::collections::HashSet::new();
    for client in clients {
        let client_id = client
            .get("client_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !client.is_object() || !is_client_id(client_id) {
            return Err(error("client record has an invalid client_id".to_string()));
        }
        if !seen.insert(client_id.to_string()) {
            return Err(error("duplicate client_id".to_string()));
        }
        if !client
            .get("secret_sha256")
            .and_then(Value::as_str)
            .is_some_and(is_secret_hash)
        {
            return Err(error(format!(
                "client {client_id} has an invalid secret hash"
            )));
        }
        let prefixes_ok = client
            .get("redirect_prefixes")
            .and_then(Value::as_array)
            .is_some_and(|prefixes| {
                !prefixes.is_empty()
                    && prefixes.iter().all(|prefix| {
                        prefix.as_str().is_some_and(|prefix| {
                            prefix.starts_with("https://") && prefix.ends_with('/')
                        })
                    })
            });
        if !prefixes_ok {
            return Err(error(format!(
                "client {client_id} has invalid redirect_prefixes"
            )));
        }
        let scopes_ok = client
            .get("scopes")
            .and_then(Value::as_array)
            .is_some_and(|scopes| {
                !scopes.is_empty()
                    && scopes.iter().all(|scope| {
                        scope
                            .as_str()
                            .is_some_and(|scope| SUPPORTED_SCOPES.contains(&scope))
                    })
            });
        if !scopes_ok {
            return Err(error(format!("client {client_id} has invalid scopes")));
        }
    }
    Ok(data.clone())
}

pub fn validate_operator(data: &Value) -> Result<Value, OAuthFileError> {
    let error = |message: &str| OAuthFileError(message.to_string());
    let record = data.get("scrypt");
    let layout_ok = record.is_some_and(|record| {
        record.as_object().is_some_and(|keys| {
            keys.len() == 5
                && ["n", "r", "p", "salt", "hash"]
                    .iter()
                    .all(|key| keys.contains_key(*key))
        })
    }) && data.get("username").is_some_and(Value::is_string);
    if !layout_ok {
        return Err(error("operator file has an unsupported layout"));
    }
    use base64::Engine;
    for key in ["salt", "hash"] {
        let text = record
            .unwrap()
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("");
        if base64::engine::general_purpose::STANDARD
            .decode(text)
            .is_err()
        {
            return Err(error("operator file has invalid encoding"));
        }
    }
    Ok(data.clone())
}

// --- scrypt --------------------------------------------------------

fn pbkdf2_sha256(password: &[u8], salt: &[u8], out: &mut [u8]) {
    // PBKDF2 with a single iteration, as scrypt uses it.
    let mut block_index: u32 = 1;
    let mut offset = 0;
    while offset < out.len() {
        let mut message = salt.to_vec();
        message.extend_from_slice(&block_index.to_be_bytes());
        let mac = hmac_sha256(password, &message);
        let take = (out.len() - offset).min(32);
        out[offset..offset + take].copy_from_slice(&mac[..take]);
        offset += take;
        block_index += 1;
    }
}

fn salsa208(block: &mut [u8; 64]) {
    let mut words = [0u32; 16];
    for (index, word) in words.iter_mut().enumerate() {
        *word = u32::from_le_bytes(block[index * 4..index * 4 + 4].try_into().unwrap());
    }
    let original = words;
    for _ in 0..4 {
        // Column round then row round (Salsa20/8 = 4 double rounds).
        words[4] ^= (words[0].wrapping_add(words[12])).rotate_left(7);
        words[8] ^= (words[4].wrapping_add(words[0])).rotate_left(9);
        words[12] ^= (words[8].wrapping_add(words[4])).rotate_left(13);
        words[0] ^= (words[12].wrapping_add(words[8])).rotate_left(18);
        words[9] ^= (words[5].wrapping_add(words[1])).rotate_left(7);
        words[13] ^= (words[9].wrapping_add(words[5])).rotate_left(9);
        words[1] ^= (words[13].wrapping_add(words[9])).rotate_left(13);
        words[5] ^= (words[1].wrapping_add(words[13])).rotate_left(18);
        words[14] ^= (words[10].wrapping_add(words[6])).rotate_left(7);
        words[2] ^= (words[14].wrapping_add(words[10])).rotate_left(9);
        words[6] ^= (words[2].wrapping_add(words[14])).rotate_left(13);
        words[10] ^= (words[6].wrapping_add(words[2])).rotate_left(18);
        words[3] ^= (words[15].wrapping_add(words[11])).rotate_left(7);
        words[7] ^= (words[3].wrapping_add(words[15])).rotate_left(9);
        words[11] ^= (words[7].wrapping_add(words[3])).rotate_left(13);
        words[15] ^= (words[11].wrapping_add(words[7])).rotate_left(18);
        words[1] ^= (words[0].wrapping_add(words[3])).rotate_left(7);
        words[2] ^= (words[1].wrapping_add(words[0])).rotate_left(9);
        words[3] ^= (words[2].wrapping_add(words[1])).rotate_left(13);
        words[0] ^= (words[3].wrapping_add(words[2])).rotate_left(18);
        words[6] ^= (words[5].wrapping_add(words[4])).rotate_left(7);
        words[7] ^= (words[6].wrapping_add(words[5])).rotate_left(9);
        words[4] ^= (words[7].wrapping_add(words[6])).rotate_left(13);
        words[5] ^= (words[4].wrapping_add(words[7])).rotate_left(18);
        words[11] ^= (words[10].wrapping_add(words[9])).rotate_left(7);
        words[8] ^= (words[11].wrapping_add(words[10])).rotate_left(9);
        words[9] ^= (words[8].wrapping_add(words[11])).rotate_left(13);
        words[10] ^= (words[9].wrapping_add(words[8])).rotate_left(18);
        words[12] ^= (words[15].wrapping_add(words[14])).rotate_left(7);
        words[13] ^= (words[12].wrapping_add(words[15])).rotate_left(9);
        words[14] ^= (words[13].wrapping_add(words[12])).rotate_left(13);
        words[15] ^= (words[14].wrapping_add(words[13])).rotate_left(18);
    }
    for (index, word) in words.iter_mut().enumerate() {
        *word = word.wrapping_add(original[index]);
        block[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
}

fn block_mix(input: &[u8], r: usize) -> Vec<u8> {
    let blocks = 2 * r;
    let mut x: [u8; 64] = input[(blocks - 1) * 64..blocks * 64].try_into().unwrap();
    let mut y = vec![0u8; blocks * 64];
    for index in 0..blocks {
        for (byte, other) in x.iter_mut().zip(&input[index * 64..index * 64 + 64]) {
            *byte ^= other;
        }
        salsa208(&mut x);
        y[index * 64..index * 64 + 64].copy_from_slice(&x);
    }
    let mut out = vec![0u8; blocks * 64];
    for index in 0..r {
        out[index * 64..index * 64 + 64].copy_from_slice(&y[2 * index * 64..(2 * index + 1) * 64]);
        out[(r + index) * 64..(r + index + 1) * 64]
            .copy_from_slice(&y[(2 * index + 1) * 64..(2 * index + 2) * 64]);
    }
    out
}

fn romix(block: &mut [u8], n: usize, r: usize) {
    let mut x = block.to_vec();
    let mut v = Vec::with_capacity(n);
    for _ in 0..n {
        v.push(x.clone());
        x = block_mix(&x, r);
    }
    for _ in 0..n {
        let last = &x[(2 * r - 1) * 64..2 * r * 64];
        let integer = u64::from_le_bytes(last[..8].try_into().unwrap());
        let j = (integer % n as u64) as usize;
        for (byte, other) in x.iter_mut().zip(&v[j]) {
            *byte ^= other;
        }
        x = block_mix(&x, r);
    }
    block.copy_from_slice(&x);
}

pub fn scrypt(
    password: &[u8],
    salt: &[u8],
    n: u32,
    r: u32,
    p: u32,
    dklen: usize,
) -> Option<Vec<u8>> {
    if n < 2 || !n.is_power_of_two() {
        return None;
    }
    let block_size = 128 * r as usize;
    if block_size * n as usize > SCRYPT_MAXMEM || block_size * p as usize > SCRYPT_MAXMEM {
        return None;
    }
    let mut b = vec![0u8; block_size * p as usize];
    pbkdf2_sha256(password, salt, &mut b);
    for index in 0..p as usize {
        romix(
            &mut b[index * block_size..(index + 1) * block_size],
            n as usize,
            r as usize,
        );
    }
    let mut out = vec![0u8; dklen];
    pbkdf2_sha256(password, &b, &mut out);
    Some(out)
}

pub fn hash_password(password: &str) -> Value {
    use base64::Engine;
    let salt = crate::db::util::random_bytes(16);
    let digest = scrypt(password.as_bytes(), &salt, SCRYPT_N, SCRYPT_R, SCRYPT_P, 32)
        .expect("fixed scrypt parameters");
    serde_json::json!({
        "n": SCRYPT_N, "r": SCRYPT_R, "p": SCRYPT_P,
        "salt": base64::engine::general_purpose::STANDARD.encode(&salt),
        "hash": base64::engine::general_purpose::STANDARD.encode(&digest),
    })
}

pub fn verify_password(record: &Value, password: &str) -> bool {
    use base64::Engine;
    let engine = base64::engine::general_purpose::STANDARD;
    let (Ok(salt), Ok(expected)) = (
        engine.decode(record.get("salt").and_then(Value::as_str).unwrap_or("")),
        engine.decode(record.get("hash").and_then(Value::as_str).unwrap_or("")),
    ) else {
        return false;
    };
    let (Some(n), Some(r), Some(p)) = (
        record.get("n").and_then(Value::as_i64),
        record.get("r").and_then(Value::as_i64),
        record.get("p").and_then(Value::as_i64),
    ) else {
        return false;
    };
    let (Ok(n), Ok(r), Ok(p)) = (u32::try_from(n), u32::try_from(r), u32::try_from(p)) else {
        return false;
    };
    match scrypt(password.as_bytes(), &salt, n, r, p, 32) {
        Some(digest) => constant_time_eq(&digest, &expected),
        None => false,
    }
}

// --- Reloading JSON files ------------------------------------------

pub(super) struct ReloadingFile {
    path: std::path::PathBuf,
    label: String,
    validator: fn(&Value) -> Result<Value, OAuthFileError>,
    state: Mutex<ReloadingState>,
}

struct ReloadingState {
    signature: Option<Signature>,
    data: Option<Value>,
    error: Option<String>,
}

impl ReloadingFile {
    pub(super) fn new(
        path: &str,
        label: &str,
        validator: fn(&Value) -> Result<Value, OAuthFileError>,
    ) -> Self {
        ReloadingFile {
            path: std::path::PathBuf::from(path),
            label: label.to_string(),
            validator,
            state: Mutex::new(ReloadingState {
                signature: None,
                data: None,
                error: None,
            }),
        }
    }

    pub(super) fn get(&self) -> (Option<Value>, Option<String>) {
        let signature = std::fs::metadata(&self.path)
            .map(|info| (info.dev(), info.ino(), info.mtime_nsec(), info.size()))
            .ok();
        let mut state = self.state.lock().expect("reloading lock");
        if signature.is_none() || signature != state.signature || state.error.is_some() {
            match read_private_json(&self.path, &self.label)
                .and_then(|(data, sig)| (self.validator)(&data).map(|data| (data, sig)))
            {
                Ok((data, sig)) => {
                    state.data = Some(data);
                    state.error = None;
                    state.signature = Some(sig);
                }
                Err(error) => {
                    state.data = None;
                    state.error = Some(error.0);
                    state.signature = signature;
                }
            }
        }
        (state.data.clone(), state.error.clone())
    }
}

// --- SQLite state store ----------------------------------------------
