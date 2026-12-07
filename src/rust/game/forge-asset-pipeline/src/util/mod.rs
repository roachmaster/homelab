//! Dependency-light strict JSON, canonical PNG, and SHA-256 helpers for `forge-asset-pipeline`.

pub mod json_strict;
pub mod png;
#[cfg(test)]
mod tests;

pub use json_strict::{canonical_json_bytes, parse_unique_json, sha256_hex};
pub use png::{canonical_png, encode_rgba_png, parse_png_dimensions, PNG_MAGIC};
