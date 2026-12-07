//! Application-scoped Cloudflare Access verification for installed HTTP origins.
//! Key material comes from operator configuration. Request headers never select a key source.

#[cfg(test)]
mod tests;
mod verifier;

pub use verifier::{AccessPrincipal, AccessVerifier, ASSERTION_HEADER};
