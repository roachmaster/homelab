//! Reusable single-user, loopback-only HTTP/1.1 UI web-host primitives.
//!
//! This crate owns bounded synchronous HTTP/1.1 loopback framing and serving,
//! single-operator CSP/CSRF browser session machinery, and rooted-FS
//! manifest-verified static asset serving without IDE, remote-TLS, game,
//! studio, or database dependencies.

pub mod assets;
pub mod http;
pub mod session;

pub use assets::{
    matches_digest, AssetError, AssetFactory, AssetReader, Assets, BundleSpec, RootedFsReader,
    MAX_MANIFEST_BYTES, MAX_UI_ASSET_BYTES, UI_ABI_VERSION, UI_ASSET_NAMES, UI_FORMAT_VERSION,
};
pub use http::{
    browser_admitted, complete_request, read_head, refuse_expired, refuse_expired_with_csp,
    remaining, serve, serve_next, status_reason, write_response, write_response_with_csp,
    Incoming, LimitedBytes, Rejection, Request, Response, RouteDecision, ServeError, ServeOutcome,
    ServerConfig, DEFAULT_CSP, MAX_HEADER_BYTES, RESERVED_PREFIXES,
};
pub use session::{
    constant_time_token_eq, https_authority, random_token, validate_csp, ResumeOutcome, Session,
    SessionAuth, SessionConfig, SessionError, DEFAULT_COOKIE_NAME, DEFAULT_COOKIE_PATH,
    DEFAULT_CSRF_HEADER, DEFAULT_MAX_PAIRING_ATTEMPTS, DEFAULT_PAIRING_TTL, DEFAULT_SESSION_TTL,
    MAX_PAIRING_TTL, MAX_SESSION_TTL, TOKEN_HEX_LEN,
};
