//! Trusted external delivery (work_external_delivery.py).
//! Models never receive these credentials.
//!
//! The API coordinator only queues durable actions. This
//! separate worker owns Git, Jenkins and guarded main
//! publication, with explicit scoped factories and leases.
//! This module carries the value contracts, the delivery
//! configuration, and the Jenkins CLI port; the trusted
//! provider, its factory, and the worker live in
//! trusted_delivery_provider.rs.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::external_step::validate_gate_reference;

use crate::publication::ci_contract::{
    legacy_checks, CiGateContract, CiGateContractFactory, LEGACY_PROFILE, SCOPED_PROFILE,
};
use crate::publication::durable_files::read_private;
use crate::publication::publication_clients::PublicationError;

pub const EPHEMERAL_BRANCH_PREFIX: &str = "forge/external-candidate-";
pub const PARAMETERS: [&str; 7] = [
    "FORGE_ACTION_ID",
    "FORGE_WORKFLOW_ID",
    "FORGE_CANDIDATE_COMMIT",
    "FORGE_CANDIDATE_TREE",
    "FORGE_EXPECTED_MAIN",
    "FORGE_GATE_MANIFEST",
    "FORGE_CORRELATION_ID",
];

pub const ARTIFACT_REJECTION_CODES: [&str; 3] = [
    "private_or_generated_artifact",
    "private_key_artifact",
    "access_token_artifact",
];

/// The delivery error taxonomy: Python's ValueError (a plain
/// message), PublicationError (a code), ObservationUnavailable
/// (a bounded observation cannot establish completion or
/// absence), LeaseLost (the require_lease fence), and a
/// permanent source-artifact rejection.
#[derive(Debug)]
pub enum DeliveryError {
    Value(String),
    Publication(PublicationError),
    Unavailable(String),
    LeaseLost,
    Artifacts(Box<SourceArtifactRejected>),
}

impl DeliveryError {
    pub fn value(message: impl Into<String>) -> Self {
        DeliveryError::Value(message.into())
    }
}

impl std::fmt::Display for DeliveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DeliveryError::Value(message) => write!(f, "{message}"),
            DeliveryError::Publication(error) => write!(f, "{}", error.code()),
            DeliveryError::Unavailable(message) => write!(f, "{message}"),
            DeliveryError::LeaseLost => write!(f, "Delivery worker lease is no longer active"),
            DeliveryError::Artifacts(error) => write!(f, "{}", error.code),
        }
    }
}

impl std::error::Error for DeliveryError {}

impl From<PublicationError> for DeliveryError {
    fn from(error: PublicationError) -> Self {
        DeliveryError::Publication(error)
    }
}

impl From<String> for DeliveryError {
    fn from(message: String) -> Self {
        DeliveryError::Value(message)
    }
}

pub type DeliveryResult<T> = Result<T, DeliveryError>;

/// The require_lease fence: called before and after every
/// effect; failure aborts the action as LeaseLost.
pub type RequireLease<'a> = dyn Fn() -> DeliveryResult<()> + 'a;

pub(super) fn value_error<T>(message: &str) -> DeliveryResult<T> {
    Err(DeliveryError::value(message.to_string()))
}

/// Permanent source rejection; diagnostics contain
/// paths/codes, never bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceArtifactRejected {
    pub code: String,
    pub candidate_commit: String,
    pub candidate_tree: String,
    pub prepared_tree: String,
    pub rejections: Vec<(String, String)>,
    pub rejected_count: i64,
}

impl SourceArtifactRejected {
    pub fn new(
        candidate_commit: &str,
        candidate_tree: &str,
        prepared_tree: &str,
        rejections: Vec<(String, String)>,
        rejected_count: i64,
    ) -> Result<Self, String> {
        let candidate_commit = uid_sha(candidate_commit)?;
        let candidate_tree = uid_sha(candidate_tree)?;
        let prepared_tree = uid_sha(prepared_tree)?;
        let valid = !rejections.is_empty()
            && rejections.len() <= 32
            && (rejections.len() as i64) <= rejected_count
            && rejected_count <= 20000
            && rejections.iter().all(|(path, code)| {
                !path.is_empty()
                    && path.len() <= 1024
                    && !path.starts_with('/')
                    && !path.chars().any(|ch| (ch as u32) < 32)
                    && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
                    && ARTIFACT_REJECTION_CODES.contains(&code.as_str())
            });
        if !valid {
            return Err("Invalid source rejection diagnostics".to_string());
        }
        Ok(SourceArtifactRejected {
            code: "source_artifact_rejected".to_string(),
            candidate_commit,
            candidate_tree,
            prepared_tree,
            rejections,
            rejected_count,
        })
    }

    pub fn result(&self) -> Value {
        let paths = self
            .rejections
            .iter()
            .take(4)
            .map(|(path, _)| {
                let bytes = path.as_bytes();
                if bytes.len() > 256 {
                    let mut end = 256;
                    while end > 0 && !path.is_char_boundary(end) {
                        end -= 1;
                    }
                    // Python decodes the 256-byte prefix with
                    // errors='ignore': drop a trailing partial
                    // sequence the same way.
                    format!("{}...", &path[..end])
                } else {
                    path.clone()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let rejections: Vec<Value> = self
            .rejections
            .iter()
            .map(|(path, code)| json!({"path": path, "code": code}))
            .collect();
        json!({
            "status": "failed",
            "receipt": {
                "stage": "source_preparation",
                "reason": self.code,
                "candidate_commit": self.candidate_commit,
                "candidate_tree": self.candidate_tree,
                "prepared_tree": self.prepared_tree,
                "rejected_count": self.rejected_count,
                "rejections": rejections,
            },
            "summary": format!(
                "Trusted source preparation rejected {} private or generated artifacts. Paths (up to four shown): {}. Remove all rejected artifacts from the submitted Git tree, preserve the implementation and approved Plan, and return a fresh exact candidate manifest.",
                self.rejected_count, paths
            ),
        })
    }
}

pub fn validate_uid(value: &str) -> DeliveryResult<String> {
    match Uuid::parse_str(value) {
        Ok(parsed) if parsed.to_string() == value => Ok(value.to_string()),
        _ => value_error("Invalid delivery UUID"),
    }
}

pub(super) fn uid_sha(value: &str) -> Result<String, String> {
    sha(value).map_err(|error| error.to_string())
}

pub fn sha(value: &str) -> DeliveryResult<String> {
    if value.len() == 40
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(value.to_string())
    } else {
        value_error("Invalid delivery commit")
    }
}

pub fn digest(value: &str) -> DeliveryResult<String> {
    if value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(value.to_string())
    } else {
        value_error("Invalid delivery digest")
    }
}

/// The Jenkins gate is a named contract
/// `<profile>:<branch_scope>`; a legacy 64-hex manifest
/// digest is still accepted.
pub fn gate_ref(value: &str) -> DeliveryResult<String> {
    validate_gate_reference(&json!(value))
        .map_err(|_| DeliveryError::value("Invalid delivery gate".to_string()))
}

pub fn canonical_bytes(value: &Value) -> Vec<u8> {
    crate::canonical::canonical_json(value).into_bytes()
}

pub const NATIVE_ACTION_FIELDS: [&str; 10] = [
    "owner_id",
    "project_alias",
    "task_id",
    "attempt_id",
    "review_id",
    "workflow_id",
    "correlation_id",
    "candidate_commit",
    "candidate_tree",
    "native_gate_manifest_sha256",
];

/// Native Jenkins action id from a fixed tuple of
/// already-typed fields. No JSON canonicalization: the name
/// is the frozen version plus the fields joined by '|', a
/// character no field may contain.
pub fn native_action_id(version: &str, identity: &Value) -> DeliveryResult<String> {
    let mut values = Vec::new();
    for key in NATIVE_ACTION_FIELDS {
        let value = identity[key].as_str().unwrap_or_default();
        if value.is_empty() || value.contains('|') {
            return value_error("Invalid native action identity");
        }
        values.push(value);
    }
    let namespace = Uuid::parse_str(identity["workflow_id"].as_str().unwrap_or_default())
        .map_err(|_| DeliveryError::value("Invalid native action identity"))?;
    let name = format!("{}:{}", version, values.join("|"));
    Ok(Uuid::new_v5(&namespace, name.as_bytes()).to_string())
}

/// The pre-0d derivation, kept so in-flight actions finish
/// under their old ids.
pub fn legacy_native_action_id(version: &str, identity: &Value) -> DeliveryResult<String> {
    let namespace = Uuid::parse_str(identity["workflow_id"].as_str().unwrap_or_default())
        .map_err(|_| DeliveryError::value("Invalid native action identity"))?;
    let hashed = format!("{:x}", Sha256::digest(canonical_bytes(identity)));
    let name = format!("{version}:{hashed}");
    Ok(Uuid::new_v5(&namespace, name.as_bytes()).to_string())
}

/// Every action id a frozen identity may legitimately carry.
pub fn native_action_ids(version: &str, identity: &Value) -> DeliveryResult<Vec<String>> {
    let mut ids = vec![legacy_native_action_id(version, identity)?];
    if let Ok(current) = native_action_id(version, identity) {
        if !ids.contains(&current) {
            ids.push(current);
        }
    }
    Ok(ids)
}

pub(super) fn is_branch_name(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 128
        && (bytes[0].is_ascii_alphanumeric())
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'/' | b'-'))
}

pub fn validate_branch_name(value: &str) -> DeliveryResult<String> {
    if !is_branch_name(value)
        || value.contains("..")
        || value.contains("//")
        || value.contains("@{")
        || value.ends_with('/')
        || value.ends_with('.')
    {
        return value_error("Invalid Git branch name");
    }
    for part in value.split('/') {
        if matches!(part, "" | "." | "..") || part.starts_with('.') || part.ends_with(".lock") {
            return value_error("Invalid Git branch name component");
        }
    }
    Ok(value.to_string())
}

pub(super) fn is_branch_slug(value: &str) -> bool {
    // [a-z0-9](?:[a-z0-9._-]{0,56}[a-z0-9])?
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > 58 {
        return false;
    }
    let lower_alnum = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    if !lower_alnum(bytes[0]) {
        return false;
    }
    if bytes.len() == 1 {
        return true;
    }
    lower_alnum(bytes[bytes.len() - 1])
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|byte| lower_alnum(*byte) || matches!(byte, b'.' | b'_' | b'-'))
}

/// This module's own slug derivation (the delivery file
/// defines it locally rather than importing the agent-branch
/// one).
pub fn canonical_branch_slug(branch_name: &str) -> DeliveryResult<String> {
    let branch = validate_branch_name(branch_name)?;
    let digest16 = &format!("{:x}", Sha256::digest(branch.as_bytes()))[..16];
    let mut sanitized = String::new();
    let mut last_was_dash = false;
    for ch in branch.to_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_') {
            sanitized.push(ch);
            last_was_dash = false;
        } else if ch == '-' || !last_was_dash {
            // [^a-z0-9._-]+ collapses a run to one '-', then
            // -{2,} collapses again: equivalent to one dash
            // per run of disallowed-or-dash characters.
            if ch == '-' && last_was_dash {
                continue;
            }
            sanitized.push('-');
            last_was_dash = true;
        }
    }
    let sanitized = sanitized.trim_matches(|ch| matches!(ch, '.' | '_' | '-'));
    let mut prefix: String = sanitized.chars().take(40).collect();
    while prefix.ends_with(['.', '_', '-']) {
        prefix.pop();
    }
    if prefix.is_empty() || !prefix.chars().next().unwrap().is_ascii_alphanumeric() {
        prefix = "b".to_string();
    }
    let slug = format!("{prefix}-{digest16}");
    if !is_branch_slug(&slug) {
        return value_error("Canonical branch slug failed validation");
    }
    Ok(slug)
}

pub fn derive_branch_scope(
    candidate_commit: &str,
    expected_main: &str,
    source_branch: Option<&str>,
) -> DeliveryResult<String> {
    sha(candidate_commit)?;
    sha(expected_main)?;
    let Some(branch) = source_branch else {
        return Ok(if candidate_commit == expected_main {
            "main".to_string()
        } else {
            "detached".to_string()
        });
    };
    let branch = validate_branch_name(branch)?;
    if branch == "main" {
        if candidate_commit != expected_main {
            return value_error("Non-main candidate cannot claim main branch scope");
        }
        return Ok("main".to_string());
    }
    Ok(format!("branch/{}", canonical_branch_slug(&branch)?))
}

pub fn validate_branch_scope(
    scope: &str,
    candidate_commit: &str,
    expected_main: &str,
) -> DeliveryResult<String> {
    sha(candidate_commit)?;
    sha(expected_main)?;
    if scope == "main" {
        if candidate_commit != expected_main {
            return value_error("Main branch scope requires candidate_commit == expected_main");
        }
        return Ok("main".to_string());
    }
    if scope == "detached" {
        return Ok("detached".to_string());
    }
    if !scope.contains("..")
        && scope
            .strip_prefix("branch/")
            .map(is_branch_slug)
            .unwrap_or(false)
    {
        return Ok(scope.to_string());
    }
    value_error("Invalid delivery branch scope")
}

pub fn protected_delivery_gate(path: &str, profile: &str) -> bool {
    let contract = CiGateContractFactory::new(profile)
        .map(|factory| factory.create())
        .unwrap_or_else(|_| CiGateContractFactory::new(LEGACY_PROFILE).unwrap().create());
    protected_delivery_gate_for(path, &contract)
}

pub fn protected_delivery_gate_for(path: &str, contract: &CiGateContract) -> bool {
    let profile = contract.profile.clone();
    contract.protects(path, |candidate| {
        crate::worker::review_job::protected_gate_path(candidate, &profile)
    }) || path.starts_with("src/resources/deploy/mission-control/jenkins/")
        || path.rsplit('/').next().unwrap_or(path) == "work_external_delivery.py"
}

/// Compute the source map and operator-owned installed
/// verifier identity. legacy_digest=true returns the old
/// canonical-policy digest instead of the contract name;
/// only historical repair proofs need it.
pub fn jenkins_gate_manifest(
    config: &DeliveryConfig,
    files: &BTreeMap<String, Value>,
    branch_scope: Option<&str>,
    legacy_digest: bool,
) -> DeliveryResult<(String, String, String)> {
    let contract = contract_for_config(config)?;
    let protected: BTreeMap<String, Value> = files
        .iter()
        .filter(|(path, _)| protected_delivery_gate_for(path, &contract))
        .map(|(path, value)| (path.clone(), value.clone()))
        .collect();
    let protected_value = Value::Object(protected.into_iter().collect::<Map<_, _>>());
    let source_digest = format!("{:x}", Sha256::digest(canonical_bytes(&protected_value)));
    let helper_digest = format!(
        "{:x}",
        Sha256::digest(read_private(
            &config.verifier,
            verifier_maximum(&config.verification_profile),
            Some(0)
        )?)
    );
    let plan = contract
        .plan(branch_scope.unwrap_or("detached"))
        .map_err(DeliveryError::value)?;
    let scoped = contract.profile == SCOPED_PROFILE
        || crate::publication::ci_phases::is_event_profile(&contract.profile);
    let mut policy = json!({
        "version": plan.result_version(),
        "provider": "jenkins",
        "profile": contract.profile,
        "checks": if scoped { json!(plan.checks) } else { json!(legacy_checks()) },
        "verifier_sha256": helper_digest,
        "source_gate_sha256": source_digest,
    });
    if scoped {
        let Some(scope) = branch_scope else {
            return value_error("Scoped verification requires an explicit branch scope");
        };
        policy["branch_scope"] = json!(scope);
    }
    if crate::publication::ci_phases::is_event_profile(&contract.profile) {
        let phases: Vec<Value> = plan
            .phases
            .iter()
            .map(|phase| {
                json!({
                    "phase_id": phase.phase_id,
                    "kind": phase.kind,
                    "argv": phase.argv,
                    "logical_gate": phase.logical_gate,
                })
            })
            .collect();
        policy["phase_plan"] = json!(phases);
    }
    let gate = if scoped && !legacy_digest {
        format!("{}:{}", contract.profile, branch_scope.unwrap_or_default())
    } else {
        format!("{:x}", Sha256::digest(canonical_bytes(&policy)))
    };
    Ok((source_digest, helper_digest, gate))
}

pub fn contract_for_config(config: &DeliveryConfig) -> DeliveryResult<CiGateContract> {
    CiGateContractFactory::new(&config.verification_profile)
        .map(|factory| factory.create())
        .map_err(DeliveryError::value)
}

mod ci_service_client;
mod config_and_ports;

pub use ci_service_client::{CiServiceClient, CiServiceConfig};
#[cfg(any(test, feature = "test-doubles"))]
pub use config_and_ports::MemoryCiVerifier;
pub use config_and_ports::{
    owner_uid, verifier_maximum, CiVerifierPort, DeliveryConfig, DeliveryProject,
};

#[cfg(test)]
mod tests;
