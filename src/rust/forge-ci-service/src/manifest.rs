//! Deterministic gate-manifest SHA-256 computation and validation for `forge-ci-service`.
//!
//! Computes an actual cryptographic SHA-256 over the closed v4 phase plan,
//! coverage rules, and pinned policy digest while retaining `gate_profile_ref`
//! (`<profile>:<scope>`) for unmodified `forge-native-ci-check` interop.

use forge_jenkins::native_policy::{
    native_coverage, native_gate_contract, native_phases_for_scope, native_policy_sha256,
    NATIVE_PROFILE,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::error::Error;
use std::fmt;

/// Typed gate manifest contract bound to each submitted verification action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestContract {
    pub verification_profile: String,
    pub branch_scope: String,
    pub gate_profile_ref: String,
    pub policy_sha256: String,
    pub gate_manifest_sha256: String,
    pub stage_count: usize,
    pub requires_real_db: bool,
    pub requires_browser: bool,
}

/// Pure validation errors from [`build_manifest_contract`] or [`validate_manifest_hash`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestError {
    UnsupportedProfile(String),
    InvalidScope(String),
    InvalidDigest(String),
    DigestMismatch { expected: String, actual: String },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedProfile(profile) => {
                write!(f, "unsupported verification profile: {profile}")
            }
            Self::InvalidScope(scope) => write!(f, "invalid native CI branch_scope: {scope}"),
            Self::InvalidDigest(msg) => write!(f, "invalid gate_manifest_sha256: {msg}"),
            Self::DigestMismatch { expected, actual } => write!(
                f,
                "gate_manifest_sha256 mismatch: expected {expected}, got {actual}"
            ),
        }
    }
}

impl Error for ManifestError {}

fn sort_json(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k, sort_json(v)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_json).collect()),
        scalar => scalar,
    }
}

/// Serialize `value` with recursively sorted object keys so hashing is deterministic.
pub fn canonical_json_bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(&sort_json(value.clone())).expect("JSON Value serialization is infallible")
}

/// Compute lowercase hexadecimal SHA-256 of arbitrary bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn is_lower_hex_64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Build the pure [`ManifestContract`] and real SHA-256 digest for `profile` + `branch_scope`.
pub fn build_manifest_contract(
    profile: &str,
    branch_scope: &str,
) -> Result<ManifestContract, ManifestError> {
    if profile != NATIVE_PROFILE {
        return Err(ManifestError::UnsupportedProfile(profile.to_string()));
    }
    let gate_profile_ref = native_gate_contract(branch_scope)
        .map_err(|_| ManifestError::InvalidScope(branch_scope.into()))?;
    let phases = native_phases_for_scope(branch_scope)
        .map_err(|_| ManifestError::InvalidScope(branch_scope.into()))?;
    let coverage = native_coverage(branch_scope)
        .map_err(|_| ManifestError::InvalidScope(branch_scope.into()))?;
    let policy_sha256 = native_policy_sha256();
    let requires_real_db = coverage["database"].as_str() == Some("required_zero_skips");
    let requires_browser = coverage["browser"].as_str() == Some("required");

    let manifest_doc = json!({
        "version": 1,
        "verification_profile": NATIVE_PROFILE,
        "branch_scope": branch_scope,
        "gate_profile_ref": gate_profile_ref,
        "policy_sha256": policy_sha256,
        "coverage": coverage,
        "phases": phases,
    });
    let gate_manifest_sha256 = sha256_hex(&canonical_json_bytes(&manifest_doc));

    Ok(ManifestContract {
        verification_profile: NATIVE_PROFILE.to_string(),
        branch_scope: branch_scope.to_string(),
        gate_profile_ref,
        policy_sha256,
        gate_manifest_sha256,
        stage_count: phases.len(),
        requires_real_db,
        requires_browser,
    })
}

/// Validate an optional caller-supplied `gate_manifest_sha256` against `contract`.
///
/// Explicitly rejects legacy literal strings like `"forge-sdlc-jenkins-v4:main"`.
pub fn validate_manifest_hash(
    contract: &ManifestContract,
    supplied: Option<&str>,
) -> Result<(), ManifestError> {
    let Some(actual) = supplied else {
        return Ok(());
    };
    if !is_lower_hex_64(actual) {
        return Err(ManifestError::InvalidDigest(format!(
            "must be 64 lowercase hex chars, got {actual:?}"
        )));
    }
    if actual != contract.gate_manifest_sha256 {
        return Err(ManifestError::DigestMismatch {
            expected: contract.gate_manifest_sha256.clone(),
            actual: actual.to_string(),
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "manifest_test.rs"]
mod tests;
