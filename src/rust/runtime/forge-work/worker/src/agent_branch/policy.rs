use super::errors::{value_error, BranchError};
use crate::worker::config_profile::WorkerProfile;
use crate::worker::config_profile::{
    default_agent_branch, is_identifier, owned_feature_branch, validate_git_branch_name,
    validate_persistent_branch,
};
use crate::worker::contexts::sha256_hex;
use std::collections::{BTreeMap, HashSet};

/// Branch guidance for native task workspaces. Publication belongs to the publisher.
pub const AGENT_BRANCH_INSTRUCTIONS: &str = "Use only your assigned feature branch and provisioned cache. Stop on a binding mismatch. Never create, switch or rename branches. Plan and review use read-only pinned snapshots.";

pub const PERSISTENT_BRANCH_POLICY: &str = "persistent-agent-v1";
pub const EPHEMERAL_BRANCH_POLICY: &str = "ephemeral-task-v1";
pub const VALID_BRANCH_POLICIES: [&str; 2] = [PERSISTENT_BRANCH_POLICY, EPHEMERAL_BRANCH_POLICY];
pub const VALID_SYNC_STATUSES: [&str; 5] = [
    "synced_with_main",
    "behind_main",
    "rebasing",
    "conflict",
    "unknown",
];
pub const VALID_CACHE_STATUSES: [&str; 5] =
    ["hit_branch", "hit_main", "miss", "disabled", "unknown"];
pub const VALID_RESERVATION_STATUSES: [&str; 2] = ["idle", "active"];
pub const VALID_SCOPE_KINDS: [&str; 3] =
    ["native_workflow", "standalone_task", "external_workflow"];
pub const VALID_RELEASE_REASONS: [&str; 5] = [
    "merged",
    "accepted",
    "cancelled",
    "failed_terminal",
    "reconciled_terminal",
];
pub const VALID_RESERVATION_BLOCKERS: [&str; 1] = ["open_pr_awaiting_closure"];

/// work_agent_branch.validate_profile_branch with the caller's
/// allowance: a feature/* branch must be the ownership table's
/// assignment for the profile; the persistent-branch check then
/// allows non-forge branches for owned assignments and external
/// profiles.
pub fn validate_profile_branch(
    profile_alias: &str,
    branch: &str,
    allow_non_forge: bool,
) -> Result<String, BranchError> {
    let assigned = owned_feature_branch(profile_alias);
    if branch.starts_with("feature/") && assigned != Some(branch) {
        return Err(value_error(
            "Feature branch does not belong to this agent profile",
        ));
    }
    Ok(validate_persistent_branch(
        branch,
        allow_non_forge || assigned == Some(branch),
    )?)
}

/// [a-z0-9](?:[a-z0-9._-]{0,56}[a-z0-9])? as a full match.
fn is_branch_slug(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    let cell = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit();
    let mid = |ch: char| cell(ch) || matches!(ch, '.' | '_' | '-');
    match chars.len() {
        0 => false,
        1 => cell(chars[0]),
        len => {
            len <= 58
                && cell(chars[0])
                && cell(chars[len - 1])
                && chars[1..len - 1].iter().all(|ch| mid(*ch))
        }
    }
}

pub fn canonical_branch_slug(branch_name: &str) -> Result<String, BranchError> {
    let branch = validate_git_branch_name(branch_name)?;
    let digest16 = &sha256_hex(branch.as_bytes())[..16];
    let lowered = branch.to_lowercase();
    // Slugify exactly as canonical_profile_slug does: runs outside
    // [a-z0-9._-] become one '-', dash runs collapse, edges trim.
    let mut replaced = String::new();
    let mut in_run = false;
    for ch in lowered.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '.' | '_' | '-') {
            replaced.push(ch);
            in_run = false;
        } else if !in_run {
            replaced.push('-');
            in_run = true;
        }
    }
    let mut collapsed = String::new();
    let mut last_dash = false;
    for ch in replaced.chars() {
        if ch == '-' {
            if !last_dash {
                collapsed.push('-');
            }
            last_dash = true;
        } else {
            collapsed.push(ch);
            last_dash = false;
        }
    }
    let trimmed = collapsed.trim_matches(|c| c == '.' || c == '_' || c == '-');
    let mut prefix: String = trimmed.chars().take(40).collect();
    while prefix.ends_with(['.', '_', '-']) {
        prefix.pop();
    }
    if prefix.is_empty()
        || !prefix
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false)
    {
        prefix = "b".to_string();
    }
    let slug = format!("{prefix}-{digest16}");
    if !is_branch_slug(&slug) {
        return Err(value_error("Canonical branch slug failed validation"));
    }
    Ok(slug)
}

pub fn branch_scope_for_branch(branch_name: &str) -> Result<String, BranchError> {
    let validated = validate_git_branch_name(branch_name)?;
    if validated == "main" {
        return Ok("main".to_string());
    }
    Ok(format!("branch/{}", canonical_branch_slug(&validated)?))
}

pub fn validate_branch_policy(value: &str) -> Result<String, BranchError> {
    if VALID_BRANCH_POLICIES.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(value_error("Invalid branch_policy"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BranchReservation {
    pub project_alias: String,
    pub agent_profile: String,
    pub branch_name: String,
    pub branch_scope: String,
    pub scope_kind: String,
    pub scope_id: String,
    pub root_task_id: String,
    pub task_id: String,
    pub reservation_epoch: i64,
    pub head_commit_sha: Option<String>,
    pub active_candidate_commit: Option<String>,
    pub active_pr_url: Option<String>,
    pub reentrant: bool,
    pub reservation_blocker: Option<String>,
}

/// Immutable startup-frozen per-agent branch assignments.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentBranchPolicy {
    pub policy: String,
    pub profile_branches: BTreeMap<String, String>,
    pub project_overrides: BTreeMap<String, BTreeMap<String, String>>,
    pub external_profiles: HashSet<String>,
}

impl AgentBranchPolicy {
    pub fn new(
        policy: &str,
        profile_branches: BTreeMap<String, String>,
        project_overrides: BTreeMap<String, BTreeMap<String, String>>,
        external_profiles: HashSet<String>,
    ) -> Result<Self, BranchError> {
        validate_branch_policy(policy)?;
        let mut normalized_profiles = BTreeMap::new();
        for (alias, branch) in &profile_branches {
            if !is_identifier(alias) {
                return Err(value_error("Invalid agent profile alias in branch policy"));
            }
            let allow_non_forge = external_profiles.contains(alias);
            let validated = validate_profile_branch(alias, branch, allow_non_forge)?;
            normalized_profiles.insert(alias.clone(), validated);
        }
        let mut values: Vec<&String> = normalized_profiles.values().collect();
        values.sort();
        values.dedup();
        if values.len() != normalized_profiles.len() {
            return Err(value_error(
                "Duplicate persistent agent branch across profiles",
            ));
        }
        let mut normalized_projects = BTreeMap::new();
        for (project, mapping) in &project_overrides {
            if !is_identifier(project) {
                return Err(value_error("Invalid project alias in agent_branches"));
            }
            let mut effective = normalized_profiles.clone();
            let mut proj_map = BTreeMap::new();
            for (alias, branch) in mapping {
                if !is_identifier(alias) {
                    return Err(value_error("Invalid profile alias in agent_branches"));
                }
                let allow_non_forge = external_profiles.contains(alias.as_str());
                let validated = validate_profile_branch(alias, branch, allow_non_forge)?;
                proj_map.insert(alias.clone(), validated.clone());
                effective.insert(alias.clone(), validated);
            }
            let mut values: Vec<&String> = effective.values().collect();
            values.sort();
            values.dedup();
            if values.len() != effective.len() {
                return Err(BranchError::Value(format!(
                    "Duplicate persistent agent branch for project {project}"
                )));
            }
            normalized_projects.insert(project.clone(), proj_map);
        }
        Ok(AgentBranchPolicy {
            policy: policy.to_string(),
            profile_branches: normalized_profiles,
            project_overrides: normalized_projects,
            external_profiles,
        })
    }

    pub fn from_worker_and_overrides(
        profiles: &[WorkerProfile],
        policy: &str,
        project_overrides: BTreeMap<String, BTreeMap<String, String>>,
        external_profiles: HashSet<String>,
    ) -> Result<Self, BranchError> {
        let mut profile_branches = BTreeMap::new();
        for profile in profiles {
            let branch = if profile.branch.is_empty() {
                default_agent_branch(&profile.alias)?
            } else {
                profile.branch.clone()
            };
            profile_branches.insert(profile.alias.clone(), branch);
        }
        AgentBranchPolicy::new(
            policy,
            profile_branches,
            project_overrides,
            external_profiles,
        )
    }

    pub fn resolve_branch(
        &self,
        project_alias: &str,
        profile_alias: &str,
        allow_non_forge: bool,
    ) -> Result<String, BranchError> {
        if let Some(branch) = self
            .project_overrides
            .get(project_alias)
            .and_then(|mapping| mapping.get(profile_alias))
        {
            return Ok(branch.clone());
        }
        if let Some(branch) = self.profile_branches.get(profile_alias) {
            return Ok(branch.clone());
        }
        let branch = default_agent_branch(profile_alias)?;
        Ok(crate::worker::config_profile::validate_persistent_branch(
            &branch,
            allow_non_forge || self.external_profiles.contains(profile_alias),
        )?)
    }

    pub fn resolve_scope(
        &self,
        project_alias: &str,
        profile_alias: &str,
    ) -> Result<String, BranchError> {
        branch_scope_for_branch(&self.resolve_branch(project_alias, profile_alias, false)?)
    }
}
