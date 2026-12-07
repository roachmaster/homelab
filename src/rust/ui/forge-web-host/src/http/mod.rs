//! Deliberately narrow loopback HTTP/1.1 core. No chunking, upgrades, keepalive or CORS.

mod server;
mod wire;

#[cfg(test)]
mod tests;

pub use server::{
    refuse_expired, refuse_expired_with_csp, serve, serve_next, RouteDecision, ServeError,
    ServeOutcome, ServerConfig,
};
pub use wire::{
    browser_admitted, complete_request, read_head, remaining, status_reason, write_response,
    write_response_with_csp, Incoming, LimitedBytes, Rejection, Request, Response, DEFAULT_CSP,
    MAX_HEADER_BYTES, RESERVED_PREFIXES,
};
