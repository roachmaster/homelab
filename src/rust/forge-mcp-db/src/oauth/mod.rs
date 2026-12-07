//! Minimal OAuth 2.1 authorization server (mcp_oauth.py):
//! Authorization Code + PKCE (S256 only) with pre-registered
//! confidential clients, rotating refresh tokens with reuse
//! detection, RFC 7009 revocation and a single-operator password
//! login. Secrets at rest are hashed: client secrets, codes and
//! tokens with SHA-256; the operator password with scrypt
//! (hand-rolled: PBKDF2-HMAC-SHA256 + ROMix/Salsa20/8).

mod crypto_files;
mod server;
mod store;
mod types;

pub use crypto_files::{
    hash_password, read_private_json, redirect_uri_allowed, s256, scrypt, validate_clients,
    validate_operator, verify_password,
};
pub use server::{
    html_escape, unquote_plus, urlencode_pairs, AuthorizeRequest, DualAuth, OAuthServer,
};
pub use store::{is_challenge, GrantRow, OAuthStore, StoreError};
pub use types::{
    google_redirect_prefixes, OAuthError, OAuthFileError, ACCESS_PREFIX, DEFAULT_CLIENTS_FILE,
    DEFAULT_OPERATOR_FILE, DEFAULT_STATE_DB, REFRESH_PREFIX, SUPPORTED_SCOPES,
};

#[cfg(test)]
mod tests;
