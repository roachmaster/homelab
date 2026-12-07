//! Single-operator CSP/CSRF browser session lifecycle and origin validation.

mod origin;
mod state;

#[cfg(test)]
mod tests;

pub use crate::http::DEFAULT_CSP;
pub use origin::https_authority;
pub use state::{
    constant_time_token_eq, random_token, validate_csp, ResumeOutcome, Session, SessionAuth,
    SessionConfig, SessionError, DEFAULT_COOKIE_NAME, DEFAULT_COOKIE_PATH, DEFAULT_CSRF_HEADER,
    DEFAULT_MAX_PAIRING_ATTEMPTS, DEFAULT_PAIRING_TTL, DEFAULT_SESSION_TTL, MAX_PAIRING_TTL,
    MAX_SESSION_TTL, TOKEN_HEX_LEN,
};
