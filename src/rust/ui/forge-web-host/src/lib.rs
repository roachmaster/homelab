//! Reusable single-user, loopback-only HTTP/1.1 UI web-host primitives.
//!
//! This crate owns bounded synchronous HTTP/1.1 loopback framing and serving,
//! single-operator CSP/CSRF browser session machinery, rooted-FS
//! manifest-verified static asset serving, and the reusable `/forge/v1/dispatch`
//! header-routed bridge without IDE, remote-TLS, game, studio, or database
//! dependencies.

pub mod assets;
pub mod dispatch;
pub mod http;
pub mod session;

pub use assets::{
    matches_digest, AssetError, AssetFactory, AssetReader, Assets, BundleSpec, RootedFsReader,
    MAX_MANIFEST_BYTES, MAX_UI_ASSET_BYTES, UI_ABI_VERSION, UI_ASSET_NAMES, UI_FORMAT_VERSION,
};
pub use dispatch::{
    admit_session_destination, admit_with, map_dispatch_error, parse_dispatch_head, Bridge,
    BridgeBuilder, DispatchBuildError, DispatchConfig, DispatchContext, DispatchHead,
    DispatchReply, ALLOWED_FORGE_HEADERS, CONTRACT_VERSION, CONTRACT_VERSION_HEADER, DISPATCH_PATH,
    ENVELOPE_VERSION, SESSION_OPEN_DESTINATION, SESSION_RESUME_DESTINATION, TARGET_ONLY_HEADERS,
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
