use std::collections::BTreeSet;

use serde_json::Value;

use crate::flow_config::freeze_external_workflows;
use crate::pinned_recipe::VALID_MODES;
use crate::retry_policy::AGENT_RETRY_LIMIT;
use crate::workflow_policy::ProjectWorkflowPolicy;

use super::*;

// --- parse_work_config (work_config.py) ---

const CONFIG_REQUIRED_KEYS: [&str; 4] = ["owner", "allowed_projects", "allowed_modes", "profiles"];
const CONFIG_ALLOWED_KEYS: [&str; 14] = [
    "owner",
    "allowed_projects",
    "allowed_modes",
    "profiles",
    "max_pending",
    "project_labels",
    "repair_policy",
    "project_workflows",
    "external_workflows",
    "delivery_enabled",
    "delivery_repair_projects",
    "delivery_repair_authors",
    "identity_protocol",
    "workflow_policy_compatibility",
];
const PROFILE_REQUIRED_KEYS: [&str; 3] = ["backend", "model", "resource_profile"];
const PROFILE_ALLOWED_KEYS: [&str; 8] = [
    "backend",
    "model",
    "resource_profile",
    "label",
    "execution_enabled",
    "backup_models",
    "quota_handoff_profile",
    "branch",
];

fn unique_sequence(
    value: &Value,
    label: &str,
    max_items: Option<usize>,
) -> Result<Vec<String>, String> {
    let items = value
        .as_array()
        .filter(|items| !items.is_empty())
        .ok_or_else(|| format!("Invalid work {label}"))?;
    if max_items.is_some_and(|max| items.len() > max) {
        return Err(format!("Too many entries in work {label}"));
    }
    let mut result = Vec::new();
    for item in items {
        let text = item
            .as_str()
            .ok_or_else(|| format!("Invalid work {label}"))?;
        result.push(text.to_string());
    }
    if result.iter().collect::<BTreeSet<_>>().len() != result.len() {
        return Err(format!("Duplicate entry in work {label}"));
    }
    Ok(result)
}

fn freeze_workflows(
    value: &Value,
    config: &WorkApiConfig,
) -> Result<Vec<(String, ProjectWorkflowPolicy)>, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "Invalid project workflows".to_string())?;
    let mut result = Vec::new();
    for (project, raw) in object {
        if !config.allowed_projects.contains(project)
            || !["plan", "review", "implement"]
                .iter()
                .all(|mode| config.allowed_modes.iter().any(|allowed| allowed == mode))
        {
            return Err("Workflow requires granted project and all execution modes".to_string());
        }
        let raw_object = raw
            .as_object()
            .ok_or_else(|| "Invalid project workflow policy".to_string())?;
        let allowed = [
            "version",
            "author_profile",
            "reviewer_profile",
            "max_plan_revisions",
            "auto_merge",
            "merge_method",
            "additional_author_profiles",
        ];
        if !raw_object.contains_key("author_profile")
            || !raw_object.contains_key("reviewer_profile")
            || raw_object
                .keys()
                .any(|key| !allowed.contains(&key.as_str()))
        {
            return Err("Invalid project workflow policy".to_string());
        }
        if raw_object
            .get("version")
            .is_some_and(|version| version.as_str() != Some("forge-autonomy-v1"))
            || raw_object
                .get("merge_method")
                .is_some_and(|method| method.as_str() != Some("merge"))
        {
            return Err("Invalid workflow revision policy".to_string());
        }
        let max_plan_revisions = match raw_object.get("max_plan_revisions") {
            None => AGENT_RETRY_LIMIT,
            Some(number) if crate::validation::is_int(number) => number.as_i64().unwrap_or(-1),
            Some(_) => return Err("Invalid workflow revision policy".to_string()),
        };
        let auto_merge = match raw_object.get("auto_merge") {
            None => true,
            Some(Value::Bool(value)) => *value,
            Some(_) => return Err("Invalid workflow merge delegation".to_string()),
        };
        let mut policy = ProjectWorkflowPolicy::new(
            raw_object["author_profile"].as_str().unwrap_or_default(),
            raw_object["reviewer_profile"].as_str().unwrap_or_default(),
            max_plan_revisions,
            auto_merge,
        )?;
        if config.profile(&policy.author_profile).is_none()
            || config.profile(&policy.reviewer_profile).is_none()
        {
            return Err("Unknown workflow role profile".to_string());
        }
        // Freeze-time validation: the snapshot must resolve under
        // the default repair policy, exactly as Python's freeze.
        policy
            .snapshot(config, &default_repair_policy(), &native_policy_matches)
            .map_err(|error| error.to_string())?;
        if let Some(extra) = raw_object.get("additional_author_profiles") {
            let aliases = if extra.as_array().is_some_and(Vec::is_empty) {
                Vec::new()
            } else {
                unique_sequence(extra, "additional_author_profiles", Some(MAX_PROFILES))?
            };
            for alias in &aliases {
                let profile = config
                    .profile(alias)
                    .ok_or("Unknown workflow author profile")?;
                if alias == &policy.author_profile
                    || alias == &policy.reviewer_profile
                    || !profile.execution_enabled
                    || profile.is_external()
                    || owned_feature_branch(alias) != Some(profile.branch.as_str())
                    || profile.quota_handoff_profile.as_deref()
                        == Some(policy.reviewer_profile.as_str())
                {
                    return Err("Additional workflow author requires an enabled independent owned native profile".into());
                }
                let mut derived = policy.clone();
                derived.author_profile = alias.clone();
                derived
                    .snapshot(config, &default_repair_policy(), &native_policy_matches)
                    .map_err(|error| error.to_string())?;
            }
            policy.additional_author_profiles = aliases;
        }
        result.push((project.clone(), policy));
    }
    Ok(result)
}

/// work_config.parse_work_config: strictly validate and freeze a
/// raw work configuration document.
pub fn parse_work_config(raw: &Value) -> Result<WorkApiConfig, String> {
    let object = raw
        .as_object()
        .ok_or_else(|| "Work configuration must be a JSON object".to_string())?;
    if !CONFIG_REQUIRED_KEYS
        .iter()
        .all(|key| object.contains_key(*key))
        || object
            .keys()
            .any(|key| !CONFIG_ALLOWED_KEYS.contains(&key.as_str()))
    {
        return Err("Invalid work configuration keys".to_string());
    }
    let owner = validate_owner(object["owner"].as_str().unwrap_or_default())?;
    let mut allowed_projects = unique_sequence(
        &object["allowed_projects"],
        "allowed_projects",
        Some(MAX_PROJECTS),
    )?;
    for project in &allowed_projects {
        if !is_identifier_str(project) {
            return Err("Invalid work project alias".to_string());
        }
    }
    allowed_projects.sort();
    let mut allowed_modes = unique_sequence(&object["allowed_modes"], "allowed_modes", Some(3))?;
    for mode in &allowed_modes {
        if !VALID_MODES.contains(&mode.as_str()) {
            return Err("Invalid work mode".to_string());
        }
    }
    allowed_modes.sort();
    if allowed_modes.is_empty() {
        return Err("Invalid work allowed_modes".to_string());
    }
    let max_pending = match object.get("max_pending") {
        None => 32,
        Some(number) if crate::validation::is_int(number) => number.as_i64().unwrap_or(0),
        Some(_) => return Err("Invalid work max_pending".to_string()),
    };
    if !(1..=256).contains(&max_pending) {
        return Err("Invalid work max_pending".to_string());
    }
    let raw_profiles = object["profiles"]
        .as_object()
        .filter(|profiles| !profiles.is_empty() && profiles.len() <= MAX_PROFILES)
        .ok_or_else(|| {
            "Work profiles must be a non-empty object of at most 64 entries".to_string()
        })?;
    let mut profiles = Vec::new();
    for (alias, spec) in raw_profiles {
        if !is_identifier_str(alias) {
            return Err("Invalid work profile alias".to_string());
        }
        let spec = spec
            .as_object()
            .ok_or_else(|| "Invalid work profile definition".to_string())?;
        if !PROFILE_REQUIRED_KEYS
            .iter()
            .all(|key| spec.contains_key(*key))
            || spec
                .keys()
                .any(|key| !PROFILE_ALLOWED_KEYS.contains(&key.as_str()))
        {
            return Err("Invalid work profile definition".to_string());
        }
        let execution_enabled = match spec.get("execution_enabled") {
            None => None,
            Some(Value::Bool(value)) => Some(*value),
            Some(_) => return Err("Invalid work execution capability".to_string()),
        };
        let backup_models = match spec.get("backup_models") {
            None => Vec::new(),
            Some(Value::Array(items)) => {
                let mut models = Vec::new();
                for item in items {
                    models.push(
                        item.as_str()
                            .ok_or_else(|| "Invalid provider backup models".to_string())?
                            .to_string(),
                    );
                }
                models
            }
            Some(_) => return Err("Invalid provider backup models".to_string()),
        };
        profiles.push(ApiProfile::new(
            alias,
            spec["backend"].as_str().unwrap_or_default(),
            spec["model"].as_str().unwrap_or_default(),
            spec["resource_profile"].as_str().unwrap_or_default(),
            spec.get("label")
                .and_then(Value::as_str)
                .map(str::to_string),
            execution_enabled,
            backup_models,
            spec.get("quota_handoff_profile")
                .and_then(Value::as_str)
                .map(str::to_string),
            spec.get("branch")
                .and_then(Value::as_str)
                .map(str::to_string),
        )?);
    }
    profiles.sort_by(|a, b| a.alias.cmp(&b.alias));
    if profiles
        .iter()
        .map(|profile| profile.branch.clone())
        .collect::<BTreeSet<_>>()
        .len()
        != profiles.len()
    {
        return Err("Duplicate persistent agent branch across work profiles".to_string());
    }
    let mut project_labels = Vec::new();
    if let Some(labels) = object.get("project_labels") {
        let labels = labels
            .as_object()
            .ok_or_else(|| "Invalid work project_labels".to_string())?;
        for (alias, label) in labels {
            if !is_identifier_str(alias) {
                return Err("Invalid work project label alias".to_string());
            }
            if !allowed_projects.contains(alias) {
                return Err("Work project_labels key must be in allowed_projects".to_string());
            }
            project_labels.push((
                alias.clone(),
                validate_label(label.as_str().unwrap_or_default())?,
            ));
        }
    }
    project_labels.sort();
    let repair_policy = match object.get("repair_policy") {
        None => default_repair_policy(),
        Some(value) => freeze_repair_policy(value)?,
    };
    let identity_protocol = object
        .get("identity_protocol")
        .and_then(Value::as_str)
        .unwrap_or("legacy-v1")
        .to_string();
    if !matches!(identity_protocol.as_str(), "legacy-v1" | "content-v2") {
        return Err("Invalid artifact identity protocol".to_string());
    }
    let workflow_policy_compatibility = object
        .get("workflow_policy_compatibility")
        .and_then(Value::as_str)
        .unwrap_or("strict-defaults-v1")
        .to_string();
    if !matches!(
        workflow_policy_compatibility.as_str(),
        "strict-defaults-v1" | "forge-frozen-workflow-roles-v1"
    ) {
        return Err("Invalid workflow policy compatibility".to_string());
    }
    let delivery_enabled = match object.get("delivery_enabled") {
        None => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err("Invalid delivery automation configuration".to_string()),
    };
    let mut config = WorkApiConfig {
        owner,
        allowed_projects,
        allowed_modes,
        max_pending,
        profiles,
        project_labels,
        repair_policy,
        project_workflows: Vec::new(),
        external_workflows: Vec::new(),
        delivery_enabled,
        delivery_repair_projects: Vec::new(),
        identity_protocol,
        workflow_policy_compatibility,
        delivery_repair_authors: Vec::new(),
    };
    // WorkCatalog.__init__ quota-handoff validation.
    for profile in &config.profiles {
        let Some(target_alias) = &profile.quota_handoff_profile else {
            continue;
        };
        let target = config.profile(target_alias);
        let valid = target.is_some_and(|target| {
            target.backend == "codex"
                && target.execution_enabled
                && native_policy_digest(&profile.resource_profile, &profile.backend).is_some()
                && native_policy_digest(&target.resource_profile, &target.backend).is_some()
        });
        if !valid {
            return Err("Quota handoff requires an enabled native Codex profile".to_string());
        }
        for mode in ["plan", "implement"] {
            let recipe = config.resolve_recipe(target_alias, mode);
            let valid = recipe.as_ref().is_some_and(|recipe| {
                recipe.version == 2
                    && native_policy_matches(
                        Some(&recipe.resource_profile),
                        Some(&recipe.backend),
                        recipe.policy_digest.as_deref(),
                    )
            });
            if !valid {
                return Err("Quota handoff requires current immutable execution policy".to_string());
            }
        }
    }
    if let Some(workflows) = object.get("project_workflows") {
        config.project_workflows = freeze_workflows(workflows, &config)?;
    }
    for (_, policy) in &config.project_workflows {
        if let Some(author) = config.profile(&policy.author_profile) {
            if author.quota_handoff_profile.as_deref() == Some(policy.reviewer_profile.as_str()) {
                return Err(
                    "Quota handoff author and reviewer must be distinct profiles".to_string(),
                );
            }
        }
    }
    if let Some(external) = object.get("external_workflows") {
        let projects: BTreeSet<String> = config.allowed_projects.iter().cloned().collect();
        let profile_names: BTreeSet<String> = config
            .profiles
            .iter()
            .map(|profile| profile.alias.clone())
            .collect();
        let modes: BTreeSet<String> = config.allowed_modes.iter().cloned().collect();
        let frozen = freeze_external_workflows(
            external,
            &projects,
            &profile_names,
            &modes,
            &config,
            &config.native_policy_ref(),
        )?;
        config.external_workflows = frozen.into_iter().collect();
        config.external_workflows.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let mut delivery_repair_projects = Vec::new();
    if let Some(projects) = object.get("delivery_repair_projects") {
        let items = projects
            .as_array()
            .ok_or_else(|| "Invalid delivery automation configuration".to_string())?;
        for item in items {
            let alias = item.as_str().unwrap_or_default();
            if !is_identifier_str(alias) {
                return Err("Invalid delivery repair project".to_string());
            }
            delivery_repair_projects.push(alias.to_string());
        }
    }
    delivery_repair_projects.sort();
    delivery_repair_projects.dedup();
    if delivery_repair_projects
        .iter()
        .any(|alias| !config.allowed_projects.contains(alias))
        || (!delivery_repair_projects.is_empty() && !delivery_enabled)
    {
        return Err("Delivery repair requires enabled configured projects".to_string());
    }
    for alias in &delivery_repair_projects {
        let policy = config
            .project_workflow(alias)
            .map(|policy| {
                (
                    policy.author_profile.clone(),
                    policy.reviewer_profile.clone(),
                )
            })
            .or_else(|| {
                config.external_workflow(alias).map(|policy| {
                    (
                        policy.author_profile.clone(),
                        policy.reviewer_profile.clone(),
                    )
                })
            });
        let valid = policy.is_some_and(|(author, reviewer)| {
            config
                .profile(&author)
                .is_some_and(|profile| profile.execution_enabled)
                && config
                    .profile(&reviewer)
                    .is_some_and(|profile| profile.execution_enabled)
        });
        if !valid {
            return Err(
                "Delivery repair requires current enabled author and reviewer policy".to_string(),
            );
        }
    }
    config.delivery_repair_projects = delivery_repair_projects;
    if let Some(raw) = object.get("delivery_repair_authors") {
        let map = raw
            .as_object()
            .filter(|map| map.len() <= 64)
            .ok_or("Invalid delivery repair authors")?;
        for (project, author) in map {
            let author = author
                .as_str()
                .filter(|value| is_identifier_str(value))
                .ok_or("Invalid delivery repair author")?;
            if config.workflow_policy_compatibility != "forge-frozen-workflow-roles-v1" {
                return Err("Delivery repair author requires native frozen-role policy".into());
            }
            let base = config
                .project_workflow(project)
                .ok_or("Delivery repair author requires native frozen-role policy")?;
            let profile = config
                .profile(author)
                .ok_or("Invalid delivery repair author")?;
            if owned_feature_branch(author) != Some(profile.branch.as_str()) {
                return Err("Delivery repair author requires its owned feature branch".into());
            }
            if !profile.execution_enabled
                || profile.quota_handoff_profile.as_deref() == Some(base.reviewer_profile.as_str())
                || !config
                    .profile(&base.reviewer_profile)
                    .is_some_and(|p| p.execution_enabled)
                || author == base.reviewer_profile
            {
                return Err("Delivery repair requires enabled independent role profiles".into());
            }
            let mut derived = base.clone();
            derived.author_profile = author.into();
            derived
                .snapshot(&config, &config.repair_policy, &native_policy_matches)
                .map_err(|e| format!("Invalid repair workflow: {e:?}"))?;
            config
                .delivery_repair_authors
                .push((project.clone(), author.into()));
        }
    }
    Ok(config)
}
