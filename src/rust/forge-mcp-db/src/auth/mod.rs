//! Bearer-token authentication and failed-attempt rate limiting
//! (mcp_auth.py). Tokens look like `hmcp_<id>_<secret>`; only the
//! token verifier and public salt are stored.

mod bearer;
mod limiter;

#[cfg(test)]
mod tests;

pub use bearer::{
    empty_store, generate_token, generate_token_for_id, header_get, header_get_all, is_token_id,
    parse_token, read_store, salted_token_hash, token_hash, validate_store, BearerTokenAuth,
    Principal, TokenFileError, FILE_VERSION, KNOWN_SCOPES, MAX_STORE_BYTES, TOKEN_PREFIX,
};
pub use limiter::FailureLimiter;
