//! Reusable single-user, loopback-only HTTP/1.1 UI web-host primitives.
//!
//! This crate owns bounded synchronous HTTP/1.1 loopback framing and serving
//! without IDE, remote-TLS, game, studio, or database dependencies.

pub mod http;

pub use http::{
    browser_admitted, complete_request, read_head, refuse_expired, refuse_expired_with_csp,
    remaining, serve, serve_next, status_reason, write_response, write_response_with_csp,
    Incoming, LimitedBytes, Rejection, Request, Response, RouteDecision, ServeError, ServeOutcome,
    ServerConfig, DEFAULT_CSP, MAX_HEADER_BYTES, RESERVED_PREFIXES,
};
