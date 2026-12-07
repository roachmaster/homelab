//! Runner host: the HTTP dispatch surface and the inference route it serves.
//!
//! Crate-root paths `runner_http` and `runner_inference` stay as re-exports
//! from `lib.rs`.

pub mod http;
pub(crate) mod inference;
