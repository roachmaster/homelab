//! Minimal OAuth 2.1 authorization server (mcp_oauth.py):
//! Authorization Code + PKCE (S256 only) with pre-registered
//! confidential clients, rotating refresh tokens with reuse
//! detection, RFC 7009 revocation and a single-operator password
//! login. Secrets at rest are hashed: client secrets, codes and
//! tokens with SHA-256; the operator password with scrypt
//! (hand-rolled: PBKDF2-HMAC-SHA256 + ROMix/Salsa20/8).

use std::fmt;

use serde_json::Value;

pub const DEFAULT_CLIENTS_FILE: &str = "/etc/homelab-forge/mcp/oauth-clients.json";
pub const DEFAULT_OPERATOR_FILE: &str = "/etc/homelab-forge/mcp/operator.json";
pub const DEFAULT_STATE_DB: &str = "/var/lib/homelab-forge/mcp/oauth.sqlite3";
pub const SUPPORTED_SCOPES: [&str; 1] = ["read"];
pub const ACCESS_PREFIX: &str = "hmcpat_";
pub const REFRESH_PREFIX: &str = "hmcprt_";
pub(super) const FILE_VERSION: i64 = 1;
pub(super) const SCRYPT_N: u32 = 32_768;
pub(super) const SCRYPT_R: u32 = 8;
pub(super) const SCRYPT_P: u32 = 1;
pub(super) const SCRYPT_MAXMEM: usize = 64 * 1024 * 1024;

pub fn google_redirect_prefixes() -> Vec<String> {
    let mut prefixes = Vec::new();
    for host in [
        "oauth-redirect.googleusercontent.com",
        "oauth-redirect-sandbox.googleusercontent.com",
        "oauth-redirect-test.googleusercontent.com",
    ] {
        for kind in ["r", "a"] {
            prefixes.push(format!("https://{host}/{kind}/"));
        }
    }
    prefixes
}

#[derive(Debug, Clone)]
pub struct OAuthError {
    pub error: String,
    pub description: String,
    pub status: u16,
    pub basic: bool,
}

impl OAuthError {
    pub fn new(error: &str, description: &str) -> Self {
        OAuthError {
            error: error.to_string(),
            description: description.to_string(),
            status: 400,
            basic: false,
        }
    }

    pub fn with_status(error: &str, description: &str, status: u16) -> Self {
        OAuthError {
            error: error.to_string(),
            description: description.to_string(),
            status,
            basic: false,
        }
    }

    pub fn body(&self) -> Value {
        let mut body = serde_json::json!({"error": self.error});
        if !self.description.is_empty() {
            body["error_description"] = Value::String(self.description.clone());
        }
        body
    }
}

impl fmt::Display for OAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.error, self.description)
    }
}

#[derive(Debug, Clone)]
pub struct OAuthFileError(pub String);

impl fmt::Display for OAuthFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

mod crypto_files;
mod server;
mod store;

pub use crypto_files::{
    hash_password, read_private_json, redirect_uri_allowed, s256, scrypt, validate_clients,
    validate_operator, verify_password,
};
pub use server::{
    html_escape, unquote_plus, urlencode_pairs, AuthorizeRequest, DualAuth, OAuthServer,
};
pub use store::{is_challenge, GrantRow, OAuthStore, StoreError};

#[allow(unused_imports)]
use crypto_files::{is_client_id, is_secret_hash, split_url, ReloadingFile};

#[cfg(test)]
#[path = "../oauth_test.rs"]
mod tests;

#[test]
fn scrypt_rfc7914_vector() {
    let digest = scrypt(b"password", b"NaCl", 1024, 8, 16, 64).unwrap();
    assert_eq!(
            crate::util::hex(&digest),
            "fdbabe1c9d3472007856e7190d01e9fe7c6ad7cbc8237830e77376634b3731622             eaf30d92e22a3886ff109279d9830dac727afb94a83ee6d8360cbdfa2cc0640"
                .replace(char::is_whitespace, "")
        );
}
