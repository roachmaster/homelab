//! work_config.py: the frozen work configuration the API service
//! and the workflow coordinator share (the coordinator's
//! CoordinatorConfig is the workflow subset of this document),
//! plus work_config.WorkCatalog's recipe resolution and
//! parse_work_config's strict validation. The branch helpers are
//! mirrored from work_agent_branch.py (the sibling worker crate
//! carries its own copies for its config parser).

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::flow_config::ExternalWorkflowPolicy;
use crate::pinned_recipe::{external_policy, AGY_POLICY_ID, EXTERNAL_MODEL, VALID_BACKENDS};
use crate::retry_policy::AGENT_RETRY_LIMIT;
use crate::validation::is_identifier;
use crate::workflow::NATIVE_POLICY_DIGESTS;
use crate::workflow_policy::ProjectWorkflowPolicy;

pub const CONFIG_ENV_VAR: &str = "FORGE_RUNNER_WORK_CONFIG";
pub const USAGE_CONFIG_ENV_VAR: &str = "FORGE_RUNNER_USAGE_CONFIG";
pub const MAX_CONFIG_BYTES: usize = 64 * 1024;
pub const NATIVE_POLICY_ID: &str = "forge-coding-v10";

pub(super) const MAX_PROJECTS: usize = 64;
pub(super) const MAX_PROFILES: usize = 64;
const MAX_LABEL_BYTES: usize = 128;

/// work_policy.native_policy_digest: the immutable policy digest
/// for a native resource profile + backend, when one applies.
pub fn native_policy_digest(resource_profile: &str, backend: &str) -> Option<String> {
    let digest = match resource_profile {
        NATIVE_POLICY_ID => NATIVE_POLICY_DIGESTS[0],
        AGY_POLICY_ID => NATIVE_POLICY_DIGESTS[1],
        _ => return None,
    };
    if !VALID_BACKENDS.contains(&backend) {
        return None;
    }
    if resource_profile == AGY_POLICY_ID && backend != "antigravity" {
        return None;
    }
    Some(digest.to_string())
}

/// work_policy.native_policy_matches.
pub fn native_policy_matches(
    resource_profile: Option<&str>,
    backend: Option<&str>,
    digest: Option<&str>,
) -> bool {
    match (resource_profile, backend) {
        (Some(resource), Some(backend)) => {
            native_policy_digest(resource, backend).as_deref() == digest
        }
        _ => false,
    }
}

pub(super) fn is_identifier_str(value: &str) -> bool {
    is_identifier(&json!(value))
}

/// PRINTABLE_ASCII_128_RE fullmatch plus non-blank (validate_owner /
/// validate_model share the shape).
fn is_printable_ascii_128(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

pub(super) fn validate_owner(value: &str) -> Result<String, String> {
    if value.trim().is_empty() || !is_printable_ascii_128(value) {
        return Err("Invalid work owner".to_string());
    }
    Ok(value.to_string())
}

pub(super) fn validate_label(value: &str) -> Result<String, String> {
    if value.trim().is_empty()
        || value.encode_utf16().count() == 0
        || value.len() > MAX_LABEL_BYTES
        || value.chars().any(|c| c.is_control())
    {
        return Err("Invalid work label".to_string());
    }
    Ok(value.to_string())
}

// --- work_agent_branch.py helpers (mirrored) ---

fn is_branch_name(value: &str) -> bool {
    // BRANCH_NAME_RE [A-Za-z0-9][A-Za-z0-9._/-]{0,127}
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
}

fn is_forge_branch(value: &str) -> bool {
    // FORGE_BRANCH_RE forge/[A-Za-z0-9][A-Za-z0-9._/-]{0,121}
    value.strip_prefix("forge/").is_some_and(|rest| {
        !rest.is_empty()
            && rest.len() <= 122
            && rest
                .chars()
                .next()
                .map(|c| c.is_ascii_alphanumeric())
                .unwrap_or(false)
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
    })
}

pub fn validate_git_branch_name(value: &str) -> Result<String, String> {
    if !is_branch_name(value)
        || value.contains("..")
        || value.contains("//")
        || value.contains("@{")
        || value.ends_with('/')
        || value.ends_with('.')
    {
        return Err("Invalid Git branch name".to_string());
    }
    for part in value.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.starts_with('.')
            || part.ends_with(".lock")
        {
            return Err("Invalid Git branch name component".to_string());
        }
    }
    Ok(value.to_string())
}

pub fn canonical_profile_slug(profile_alias: &str) -> Result<String, String> {
    if !is_identifier_str(profile_alias) {
        return Err("Invalid agent profile alias for branch slug".to_string());
    }
    // Python: re.sub [^a-z0-9._-]+ -> '-' over the lowercase alias,
    // then collapse '-'+ to one '-', strip ._-, require an
    // alphanumeric start, truncate to 64, rstrip ._-, re-validate.
    let mut raw = String::new();
    let mut in_invalid_run = false;
    for c in profile_alias.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            raw.push(c);
            in_invalid_run = false;
        } else if !in_invalid_run {
            raw.push('-');
            in_invalid_run = true;
        }
    }
    let mut collapsed = String::new();
    let mut last_dash = false;
    for c in raw.chars() {
        if c == '-' {
            if !last_dash {
                collapsed.push(c);
            }
            last_dash = true;
        } else {
            collapsed.push(c);
            last_dash = false;
        }
    }
    let slug = collapsed.trim_matches(|c| c == '.' || c == '_' || c == '-');
    if slug.is_empty()
        || !slug
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
    {
        return Err("Invalid canonical profile slug".to_string());
    }
    let truncated: String = slug.chars().take(64).collect();
    let slug = truncated.trim_end_matches(['.', '_', '-']);
    if slug.is_empty()
        || slug.len() > 64
        || !slug
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err("Invalid canonical profile slug".to_string());
    }
    Ok(slug.to_string())
}

pub fn validate_persistent_branch(branch: &str, allow_non_forge: bool) -> Result<String, String> {
    let validated = validate_git_branch_name(branch)?;
    if validated == "main" {
        return Err("Persistent agent branch cannot be main".to_string());
    }
    if validated.starts_with("forge/task-") {
        return Err("Persistent agent branch cannot use ephemeral forge/task-* prefix".to_string());
    }
    if !allow_non_forge && !is_forge_branch(&validated) {
        return Err("Native persistent agent branch must be under forge/*".to_string());
    }
    Ok(validated)
}

pub fn owned_feature_branch(profile_alias: &str) -> Option<&'static str> {
    match profile_alias {
        "grok-primary" => Some("feature/grok"),
        "agy-primary" => Some("feature/agy"),
        "codex-primary" | "codex-author" => Some("feature/codex"),
        "muse-primary" | "muse-db-primary" => Some("feature/muse"),
        "dot-primary" => Some("feature/dot"),
        _ => None,
    }
}

pub fn default_agent_branch(profile_alias: &str) -> Result<String, String> {
    let branch = format!("forge/agent/{}", canonical_profile_slug(profile_alias)?);
    validate_persistent_branch(&branch, false)
}

pub fn validate_profile_branch(
    profile_alias: &str,
    branch: &str,
    allow_non_forge: bool,
) -> Result<String, String> {
    let assigned = owned_feature_branch(profile_alias);
    if branch.starts_with("feature/") && assigned != Some(branch) {
        return Err("Feature branch does not belong to this agent profile".to_string());
    }
    validate_persistent_branch(branch, allow_non_forge || assigned == Some(branch))
}

// --- Profiles and the frozen configuration ---

/// work_config.WorkProfile with __post_init__ applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiProfile {
    pub alias: String,
    pub backend: String,
    pub model: String,
    pub resource_profile: String,
    pub label: Option<String>,
    pub execution_enabled: bool,
    pub backup_models: Vec<String>,
    pub quota_handoff_profile: Option<String>,
    pub branch: String,
}

impl ApiProfile {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        alias: &str,
        backend: &str,
        model: &str,
        resource_profile: &str,
        label: Option<String>,
        execution_enabled: Option<bool>,
        backup_models: Vec<String>,
        quota_handoff_profile: Option<String>,
        branch: Option<String>,
    ) -> Result<ApiProfile, String> {
        if !is_identifier_str(alias) {
            return Err("Invalid work profile alias".to_string());
        }
        if !VALID_BACKENDS.contains(&backend) {
            return Err("Invalid work profile backend".to_string());
        }
        if model.trim().is_empty() || !is_printable_ascii_128(model) {
            return Err("Invalid work profile model".to_string());
        }
        if backup_models.len() > 4
            || backup_models
                .iter()
                .any(|m| m.trim().is_empty() || !is_printable_ascii_128(m))
            || backup_models.iter().collect::<BTreeSet<_>>().len() != backup_models.len()
            || backup_models.iter().any(|m| m == model)
            || (!backup_models.is_empty() && backend != "antigravity")
        {
            return Err("Invalid provider backup models".to_string());
        }
        if let Some(handoff) = &quota_handoff_profile {
            if !is_identifier_str(handoff) || backend != "antigravity" || handoff == alias {
                return Err("Invalid quota handoff source profile".to_string());
            }
        }
        if !is_identifier_str(resource_profile) {
            return Err("Invalid work resource profile".to_string());
        }
        if resource_profile == AGY_POLICY_ID
            && native_policy_digest(resource_profile, backend).is_none()
        {
            return Err("Unavailable native execution policy".to_string());
        }
        if let Some(label) = &label {
            validate_label(label)?;
        }
        let profile = ApiProfile {
            alias: alias.to_string(),
            backend: backend.to_string(),
            model: model.to_string(),
            resource_profile: resource_profile.to_string(),
            label,
            execution_enabled: execution_enabled.unwrap_or(!matches!(backend, "grok" | "muse")),
            backup_models,
            quota_handoff_profile,
            branch: String::new(),
        };
        if profile.is_external() && (profile.backend != "muse" || profile.model != EXTERNAL_MODEL) {
            return Err("Invalid external database work profile".to_string());
        }
        let resolved_branch = match branch {
            None => default_agent_branch(alias)?,
            Some(branch) => validate_profile_branch(alias, &branch, profile.is_external())?,
        };
        Ok(ApiProfile {
            branch: resolved_branch,
            ..profile
        })
    }

    pub fn is_external(&self) -> bool {
        external_policy(&self.resource_profile).is_some()
    }

    pub fn display_label(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.alias)
    }
}

/// work_config.freeze_repair_policy over DEFAULT_REPAIR_POLICY.
pub fn freeze_repair_policy(value: &Value) -> Result<Value, String> {
    let defaults = default_repair_policy();
    if !value.is_object() {
        return Err("Invalid owner repair policy".to_string());
    }
    let object = value.as_object().expect("object checked");
    let default_object = defaults.as_object().expect("defaults object");
    if object.keys().any(|key| !default_object.contains_key(key)) {
        return Err("Invalid owner repair policy".to_string());
    }
    let mut policy = defaults.clone();
    for (key, item) in object {
        policy[key] = item.clone();
    }
    if policy["version"].as_str() != Some("forge-repair-v1") {
        return Err("Invalid repair policy version".to_string());
    }
    for (name, minimum) in [
        ("max_rounds", 0),
        ("max_stagnant_rounds", 1),
        ("max_infrastructure_retries", 0),
    ] {
        let number = &policy[name];
        if !crate::validation::is_int(number)
            || !(minimum..=AGENT_RETRY_LIMIT).contains(&number.as_i64().unwrap_or(-1))
        {
            return Err("Invalid repair policy bound".to_string());
        }
    }
    let checks = policy["required_hosted_checks"]
        .as_array()
        .ok_or_else(|| "Invalid required hosted checks".to_string())?;
    if checks.is_empty()
        || checks.len() > 16
        || checks.iter().any(|item| !is_identifier(item))
        || checks
            .iter()
            .map(|item| item.as_str().unwrap_or_default())
            .collect::<BTreeSet<_>>()
            .len()
            != checks.len()
    {
        return Err("Invalid required hosted checks".to_string());
    }
    Ok(policy)
}

pub fn default_repair_policy() -> Value {
    json!({
        "version": "forge-repair-v1",
        "max_rounds": AGENT_RETRY_LIMIT,
        "max_stagnant_rounds": AGENT_RETRY_LIMIT,
        "max_infrastructure_retries": AGENT_RETRY_LIMIT,
        "required_hosted_checks": ["check", "pr-fast-gate", "real-browser"],
    })
}

/// work_config.WorkConfig with __post_init__ applied: the frozen
/// configuration both the API service and the coordinator read.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkApiConfig {
    pub owner: String,
    pub allowed_projects: Vec<String>,
    pub allowed_modes: Vec<String>,
    pub max_pending: i64,
    pub profiles: Vec<ApiProfile>,
    pub project_labels: Vec<(String, String)>,
    pub repair_policy: Value,
    pub project_workflows: Vec<(String, ProjectWorkflowPolicy)>,
    pub external_workflows: Vec<(String, ExternalWorkflowPolicy)>,
    pub delivery_enabled: bool,
    pub delivery_repair_projects: Vec<String>,
    pub identity_protocol: String,
    pub workflow_policy_compatibility: String,
    pub delivery_repair_authors: Vec<(String, String)>,
}

mod catalog;
mod parse;

pub use catalog::rejected_reason;
pub use parse::parse_work_config;

#[cfg(test)]
mod tests;
