use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Map, Value};
use tokio_postgres::types::ToSql;
use uuid::Uuid;

use forge_work::catalog::{AgentProfile, ProjectCatalog, Recipe, WorkCatalog};
use forge_work::external_dto::ExternalReadiness;
use forge_work::work_api::{PolicyIdentityPort, WorkCatalogPort};
use forge_work::work_config::WorkApiConfig;
use forge_work::work_error::WorkError;

use crate::client::PgSession;
use crate::config::PgConfig;
use crate::work_common::{format_ts, work_err};
use crate::work_store::PgWorkStore;

use super::{pg_work_store, MODE_ORDER, WORKER_FRESHNESS_SECONDS};

// ---------------------------------------------------------------------
// Policy identity port (WorkStore.policy_identity)
// ---------------------------------------------------------------------

pub struct PgPolicyIdentity {
    pub(super) store: PgWorkStore,
}

impl PolicyIdentityPort for PgPolicyIdentity {
    fn policy_identity(&self, project_alias: &str, kind: &str, snapshot: &Value) -> Option<Value> {
        let store = &self.store;
        let digest = snapshot.get("policy_digest")?.as_str()?;
        let document = policy_document(snapshot);
        let result = crate::work_common::run_tx(store, |tx| {
            if !identity_ready(tx)? {
                return Ok(None);
            }
            let subject = store
                .catalog
                .as_ref()
                .map(|config| config.policy_identity_subject(project_alias, kind, snapshot))
                .unwrap_or_else(|| "policy".into());
            register_identity(
                tx,
                &store.owner,
                project_alias,
                kind,
                &subject,
                &document,
                digest,
            )
        });
        result.ok().flatten()
    }
}

fn policy_document(snapshot: &Value) -> Value {
    let mut document = snapshot.clone();
    if let Some(map) = document.as_object_mut() {
        map.remove("policy_digest");
    }
    document
}

// ---------------------------------------------------------------------
// Catalog port (WorkStore.catalog)
// ---------------------------------------------------------------------

pub struct PgWorkCatalog {
    pub(super) pg: PgConfig,
    pub(super) owner: String,
    pub(super) has_external_profiles: bool,
    pub(super) delivery_enabled: bool,
    pub(super) retry_events: bool,
}

/// work_config's profile label: the frozen label or the alias.
pub(super) fn profile_label(config: &WorkApiConfig, alias: &str) -> String {
    config
        .profile(alias)
        .and_then(|profile| profile.label.clone())
        .unwrap_or_else(|| alias.to_string())
}

impl PgWorkCatalog {
    fn session(&self) -> Result<PgSession, WorkError> {
        PgSession::connect(self.pg.clone())
            .map_err(|error| WorkError::store(format!("catalog session: {error}")))
    }

    fn external_entries(&self) -> Result<Vec<ExternalReadiness>, WorkError> {
        if !self.has_external_profiles {
            return Ok(Vec::new());
        }
        let mut session = self.session()?;
        let params: &[&(dyn ToSql + Sync)] = &[&self.owner];
        let entries = session
            .call_json(
                "SELECT forge_external_agent_api.catalogue($1) AS entries",
                params,
            )
            .map_err(work_err)?
            .unwrap_or(Value::Null);
        let list = entries
            .as_array()
            .filter(|list| list.len() <= 256)
            .ok_or_else(|| WorkError::store("Invalid external readiness collection"))?;
        list.iter()
            .map(|entry| ExternalReadiness::from_value(entry).map_err(WorkError::store))
            .collect()
    }
}

impl WorkCatalogPort for PgWorkCatalog {
    fn catalog(&self, config: &WorkApiConfig) -> Result<Value, WorkError> {
        self.catalog_options(config, false)
    }
    fn catalog_options(
        &self,
        config: &WorkApiConfig,
        workflow_options: bool,
    ) -> Result<Value, WorkError> {
        if config.owner != self.owner {
            return Err(WorkError::store(
                "Catalog requires matching frozen WorkConfig",
            ));
        }
        let mut session = self.session()?;
        let external = self.external_entries()?;
        let mut worker_status = "unknown";
        let mut observed_at: Option<String> = None;
        let mut advertised_revisions: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut advertised_modes: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        let rows = {
            let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &WORKER_FRESHNESS_SECONDS];
            session
                .query_rows(
                    "SELECT worker_id, policy_digest, projects, profiles, observed_at, (observed_at >= clock_timestamp() - make_interval(secs => $2)) AS is_fresh FROM forge_agent.coding_worker_readiness WHERE owner_id = $1 ORDER BY observed_at DESC, worker_id ASC",
                    params,
                )
                .map_err(work_err)?
        };
        if let Some(first) = rows.first() {
            let observed: chrono::DateTime<chrono::Utc> = first
                .try_get("observed_at")
                .map_err(|e| WorkError::store(e.to_string()))?;
            observed_at = Some(format_ts(observed));
            worker_status = if rows
                .iter()
                .any(|row| row.try_get::<_, bool>("is_fresh").unwrap_or(false))
            {
                "ready"
            } else {
                "offline"
            };
        }
        for entry in &external {
            let Some(profile) = config.profile(&entry.profile_alias) else {
                continue;
            };
            if !config
                .allowed_projects
                .iter()
                .any(|p| p == &entry.project_alias)
                || !profile.is_external()
                || !profile.execution_enabled
            {
                continue;
            }
            if let Some(entry_observed) = &entry.observed_at {
                if observed_at
                    .as_ref()
                    .map(|current| entry_observed > current)
                    .unwrap_or(true)
                {
                    observed_at = Some(entry_observed.clone());
                }
            }
            if entry.is_fresh {
                worker_status = "ready";
                let policy_modes: &[&str] =
                    match forge_work::pinned_recipe::external_policy(&profile.resource_profile) {
                        Some((_, modes)) => modes,
                        None => &[],
                    };
                let modes: BTreeSet<String> = config
                    .allowed_modes
                    .iter()
                    .filter(|mode| policy_modes.contains(&mode.as_str()))
                    .cloned()
                    .collect();
                advertised_modes
                    .entry(entry.profile_alias.clone())
                    .or_default()
                    .extend(modes);
            } else if worker_status == "unknown" {
                worker_status = "offline";
            }
        }
        let native_digests: BTreeSet<String> = forge_work::workflow::NATIVE_POLICY_DIGESTS
            .iter()
            .map(|digest| digest.to_string())
            .collect();
        for row in &rows {
            if !row.try_get::<_, bool>("is_fresh").unwrap_or(false) {
                continue;
            }
            let projects: Value = row
                .try_get("projects")
                .map_err(|e| WorkError::store(e.to_string()))?;
            if let Some(entries) = projects.as_array() {
                for entry in entries {
                    let Some(alias) = entry.get("alias").and_then(Value::as_str) else {
                        continue;
                    };
                    if !config.allowed_projects.iter().any(|p| p == alias)
                        || advertised_revisions.contains_key(alias)
                    {
                        continue;
                    }
                    let revision = entry.get("base_revision");
                    let valid = match revision {
                        None | Some(Value::Null) => true,
                        Some(Value::String(text)) => {
                            text.len() == 40 && text.chars().all(|c| c.is_ascii_hexdigit())
                        }
                        _ => false,
                    };
                    if valid {
                        advertised_revisions.insert(
                            alias.to_string(),
                            revision.and_then(Value::as_str).map(str::to_string),
                        );
                    }
                }
            }
            let digest: String = row
                .try_get("policy_digest")
                .map_err(|e| WorkError::store(e.to_string()))?;
            if !native_digests.contains(&digest) {
                continue;
            }
            let profiles: Value = row
                .try_get("profiles")
                .map_err(|e| WorkError::store(e.to_string()))?;
            if let Some(entries) = profiles.as_array() {
                for entry in entries {
                    let Some(alias) = entry.get("alias").and_then(Value::as_str) else {
                        continue;
                    };
                    let Some(profile) = config.profile(alias) else {
                        continue;
                    };
                    if !profile.execution_enabled
                        || !forge_work::work_config::native_policy_matches(
                            Some(&profile.resource_profile),
                            Some(&profile.backend),
                            Some(&digest),
                        )
                    {
                        continue;
                    }
                    if entry.get("backend").and_then(Value::as_str) != Some(&profile.backend)
                        || entry.get("model").and_then(Value::as_str) != Some(&profile.model)
                    {
                        continue;
                    }
                    let Some(modes) = entry.get("modes").and_then(Value::as_array) else {
                        continue;
                    };
                    let valid: BTreeSet<String> = modes
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|mode| config.allowed_modes.iter().any(|m| m == mode))
                        .map(str::to_string)
                        .collect();
                    if !valid.is_empty() {
                        advertised_modes
                            .entry(alias.to_string())
                            .or_default()
                            .extend(valid);
                    }
                }
            }
        }
        {
            let params: &[&(dyn ToSql + Sync)] = &[&self.owner];
            let merged = session
                .query_rows(
                    "SELECT DISTINCT ON (a.project_alias) a.project_alias, a.finish_receipt->'receipt'->>'merge_commit' AS merge_commit FROM forge_agent.coding_workflow_actions a JOIN forge_agent.coding_workflows w USING (workflow_id) WHERE a.owner_id = $1 AND a.kind = 'merge' AND a.status = 'completed' AND a.finish_receipt->>'status' = 'merged' AND a.finish_receipt->'receipt'->>'merge_commit' = a.intent->>'merge_commit' AND w.phase = 'completed' ORDER BY a.project_alias, a.updated_at DESC, a.action_id DESC",
                    params,
                )
                .map_err(work_err)?;
            for row in &merged {
                let alias: String = row
                    .try_get("project_alias")
                    .map_err(|e| WorkError::store(e.to_string()))?;
                if config.project_workflow(&alias).is_some() {
                    let commit: Option<String> = row
                        .try_get("merge_commit")
                        .map_err(|e| WorkError::store(e.to_string()))?;
                    advertised_revisions.insert(alias, commit);
                }
            }
        }

        let mut projects = Vec::new();
        for alias in config.allowed_projects.iter().take(64) {
            let workflow = match config.project_workflow(alias) {
                Some(policy) => {
                    let snapshot = policy.snapshot(
                        config,
                        &config.repair_policy,
                        &forge_work::work_config::native_policy_matches,
                    )?;
                    Some(project_summary(&snapshot))
                }
                None => None,
            };
            let external_workflow = config
                .external_workflow(alias)
                .and_then(|policy| policy.summary(config, &config.native_policy_ref()).ok());
            let mut project = Map::new();
            project.insert("alias".to_string(), json!(alias));
            project.insert("label".to_string(), json!(config.project_label(alias)));
            project.insert(
                "base_revision".to_string(),
                advertised_revisions
                    .get(alias)
                    .cloned()
                    .flatten()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            );
            project.insert("workflow".to_string(), workflow.unwrap_or(Value::Null));
            if let Some(policy) = config.project_workflow(alias).filter(|_| workflow_options) {
                let options = policy
                    .additional_author_profiles
                    .iter()
                    .map(|author| {
                        let selected = policy
                            .for_author(author)
                            .ok_or_else(|| WorkError::store("Invalid workflow author option"))?;
                        selected
                            .snapshot(
                                config,
                                &config.repair_policy,
                                &forge_work::work_config::native_policy_matches,
                            )
                            .map(|snapshot| project_summary(&snapshot))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if !options.is_empty() {
                    project.insert("workflow_options".to_string(), Value::Array(options));
                }
            }
            project.insert(
                "external_workflow".to_string(),
                external_workflow.unwrap_or(Value::Null),
            );
            projects.push(Value::Object(project));
        }
        self.attach_policy_identities(&mut projects, config)?;
        if self.delivery_enabled {
            for project in &mut projects {
                let alias = project["alias"].as_str().unwrap_or_default().to_string();
                if let Some(head) = self.delivery_head(&mut session, &alias)? {
                    project["base_revision"] = json!(head);
                }
                if let Some(delivery) = self.delivery_projection(&mut session, &alias)? {
                    project["delivery"] = delivery;
                }
            }
        }
        let mut profiles = Vec::new();
        let mut enabled: Vec<&forge_work::work_config::ApiProfile> = config
            .profiles
            .iter()
            .filter(|profile| profile.execution_enabled)
            .collect();
        enabled.sort_by(|a, b| a.alias.cmp(&b.alias));
        for profile in enabled.into_iter().take(64) {
            let Some(modes) = advertised_modes.get(&profile.alias) else {
                continue;
            };
            if modes.is_empty() {
                continue;
            }
            let mut entry = Map::new();
            entry.insert("alias".to_string(), json!(profile.alias));
            entry.insert(
                "label".to_string(),
                json!(profile_label(config, &profile.alias)),
            );
            entry.insert("backend".to_string(), json!(profile.backend));
            entry.insert("model".to_string(), json!(profile.model));
            entry.insert(
                "modes".to_string(),
                json!(MODE_ORDER
                    .iter()
                    .filter(|mode| modes.contains(**mode))
                    .collect::<Vec<_>>()),
            );
            entry.insert("branch".to_string(), json!(profile.branch));
            if profile.is_external() {
                entry.insert("transport".to_string(), json!("external_db"));
            }
            profiles.push(Value::Object(entry));
        }
        let agent_branches = self.agent_branch_states(&mut session, config)?;
        Ok(json!({
            "projects": projects,
            "profiles": profiles,
            "worker_status": worker_status,
            "observed_at": observed_at,
            "agent_branches": agent_branches,
        }))
    }
}

fn project_summary(snapshot: &Value) -> Value {
    let mut summary = Map::new();
    for key in [
        "policy_digest",
        "author_profile",
        "reviewer_profile",
        "max_plan_revisions",
        "max_code_revisions",
        "auto_merge",
    ] {
        summary.insert(
            key.to_string(),
            snapshot.get(key).cloned().unwrap_or(Value::Null),
        );
    }
    Value::Object(summary)
}

/// Whether the identity catalog (M44) exists yet
/// (WorkStore._identity_catalog_ready).
fn identity_ready(tx: &mut crate::tx::Tx<'_, '_>) -> Result<bool, WorkError> {
    let rows = tx
        .query_rows(
            "SELECT to_regprocedure('forge_agent.coding_identity_register(text,text,text,text,jsonb,text)') IS NOT NULL AS ready",
            &[],
        )
        .map_err(work_err)?;
    Ok(rows
        .first()
        .and_then(|row| row.try_get("ready").ok())
        .unwrap_or(false))
}

/// Registers one identity and returns the wire identity object
/// (WorkStore._register_identity).
fn register_identity(
    tx: &mut crate::tx::Tx<'_, '_>,
    owner: &str,
    project_alias: &str,
    kind: &str,
    subject: &str,
    document: &Value,
    legacy_digest: &str,
) -> Result<Option<Value>, WorkError> {
    let params: &[&(dyn ToSql + Sync)] = &[
        &owner,
        &project_alias,
        &kind,
        &subject,
        document,
        &legacy_digest,
    ];
    let rows = tx
        .query_rows(
            "SELECT identity_id, generation FROM forge_agent.coding_identity_register($1,$2,$3,$4,$5,$6)",
            params,
        )
        .map_err(work_err)?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let identity_id: Uuid = row
        .try_get("identity_id")
        .map_err(|e| WorkError::store(e.to_string()))?;
    let generation: i32 = row
        .try_get("generation")
        .map_err(|e| WorkError::store(e.to_string()))?;
    Ok(Some(json!({
        "policy_id": identity_id.to_string(),
        "policy_generation": generation,
    })))
}

impl PgWorkCatalog {
    /// _attach_policy_identities: register each advertised
    /// workflow/external policy snapshot and merge its identity
    /// into the summary object.
    fn attach_policy_identities(
        &self,
        projects: &mut [Value],
        config: &WorkApiConfig,
    ) -> Result<(), WorkError> {
        let mut pending: Vec<(usize, &'static str, Option<usize>, String, Value)> = Vec::new();
        for (index, project) in projects.iter().enumerate() {
            let alias = project["alias"].as_str().unwrap_or_default().to_string();
            if project["workflow"] != Value::Null {
                if let Some(policy) = config.project_workflow(&alias) {
                    let snapshot = policy.snapshot(
                        config,
                        &config.repair_policy,
                        &forge_work::work_config::native_policy_matches,
                    )?;
                    pending.push((index, "workflow_policy", None, alias.clone(), snapshot));
                    for (option_index, author) in policy
                        .additional_author_profiles
                        .iter()
                        .enumerate()
                        .filter(|_| project.get("workflow_options").is_some())
                    {
                        let selected = policy
                            .for_author(author)
                            .ok_or_else(|| WorkError::store("Invalid workflow author option"))?;
                        let snapshot = selected.snapshot(
                            config,
                            &config.repair_policy,
                            &forge_work::work_config::native_policy_matches,
                        )?;
                        pending.push((
                            index,
                            "workflow_policy",
                            Some(option_index),
                            alias.clone(),
                            snapshot,
                        ));
                    }
                }
            }
            if project["external_workflow"] != Value::Null {
                if let Some(policy) = config.external_workflow(&alias) {
                    let snapshot = policy
                        .snapshot(config, &config.native_policy_ref())
                        .map_err(WorkError::store)?;
                    pending.push((index, "external_workflow_policy", None, alias, snapshot));
                }
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        let store = pg_work_store(config, &self.pg)?;
        let identities = crate::work_common::run_tx(&store, |tx| {
            if !identity_ready(tx)? {
                return Ok(Vec::new());
            }
            let mut resolved = Vec::new();
            for (index, kind, option_index, alias, snapshot) in &pending {
                let digest = snapshot
                    .get("policy_digest")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let document = policy_document(snapshot);
                let subject = config.policy_identity_subject(alias, kind, snapshot);
                if let Some(identity) =
                    register_identity(tx, &store.owner, alias, kind, &subject, &document, digest)?
                {
                    resolved.push((*index, *kind, *option_index, identity));
                }
            }
            Ok(resolved)
        })?;
        for (index, kind, option_index, identity) in identities {
            let key = if kind == "workflow_policy" {
                "workflow"
            } else {
                "external_workflow"
            };
            let summary = match option_index {
                Some(option_index) => &mut projects[index]["workflow_options"][option_index],
                None => &mut projects[index][key],
            };
            if let (Value::Object(summary), Value::Object(identity)) = (summary, &identity) {
                for (field, value) in identity {
                    summary.insert(field.clone(), value.clone());
                }
            }
        }
        Ok(())
    }

    fn delivery_head(
        &self,
        session: &mut PgSession,
        project_alias: &str,
    ) -> Result<Option<String>, WorkError> {
        let params: &[&(dyn ToSql + Sync)] = &[&project_alias];
        let value = session
            .call_json(
                "SELECT forge_agent.delivery_project_head($1) AS value",
                params,
            )
            .map_err(work_err)?
            .unwrap_or(Value::Null);
        Ok(value
            .get("commit_sha")
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    fn delivery_projection(
        &self,
        session: &mut PgSession,
        project_alias: &str,
    ) -> Result<Option<Value>, WorkError> {
        let function = if self.retry_events {
            "delivery_retry_projection"
        } else {
            "delivery_projection"
        };
        let sql = format!("SELECT forge_agent.{function}($1, $2) AS value");
        let task: Option<Uuid> = None;
        let params: &[&(dyn ToSql + Sync)] = &[&project_alias, &task];
        let value = session
            .call_json(&sql, params)
            .map_err(work_err)?
            .unwrap_or(Value::Null);
        Ok(if value.is_null() { None } else { Some(value) })
    }

    /// _agent_branch_states: live rows from agent_branch_state
    /// when the table is visible, with the config-derived
    /// default DTO for every other (project, profile) pair.
    fn agent_branch_states(
        &self,
        session: &mut PgSession,
        config: &WorkApiConfig,
    ) -> Result<Value, WorkError> {
        let mut live: BTreeMap<(String, String), Value> = BTreeMap::new();
        let has_table = session
            .call_bool(
                "SELECT to_regclass('forge_agent.agent_branch_state') IS NOT NULL AND has_table_privilege(current_user, 'forge_agent.agent_branch_state', 'SELECT') AS has_table",
                &[],
            )
            .map_err(work_err)?;
        if has_table {
            let projects: Vec<String> = config.allowed_projects.clone();
            let params: &[&(dyn ToSql + Sync)] = &[&self.owner, &projects];
            let rows = session
                .query_rows(
                    "SELECT project_alias, agent_profile, branch_name, branch_scope, head_commit_sha, fetched_main_sha, fetched_main_at, sync_status, conflict_paths, cache_status, cache_updated_at, last_task_id, last_correlation_id, reservation_status, active_scope_kind, active_scope_id, active_root_task_id, active_task_id, active_pr_url, reservation_epoch, reservation_blocker FROM forge_agent.agent_branch_state WHERE owner_id = $1 AND project_alias = ANY($2) ORDER BY project_alias ASC, agent_profile ASC",
                    params,
                )
                .map_err(work_err)?;
            for row in &rows {
                let dto = branch_row_dto(row)?;
                let key = (
                    dto["project_alias"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    dto["agent_profile"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                );
                live.insert(key, dto);
            }
        }
        let mut result = Vec::new();
        for project_alias in config.allowed_projects.iter().take(64) {
            let mut profiles: Vec<&forge_work::work_config::ApiProfile> =
                config.profiles.iter().collect();
            profiles.sort_by(|a, b| a.alias.cmp(&b.alias));
            for profile in profiles.into_iter().take(64) {
                if let Some(existing) = live.get(&(project_alias.clone(), profile.alias.clone())) {
                    result.push(existing.clone());
                } else {
                    let scope =
                        forge_work_worker::agent_branch::branch_scope_for_branch(&profile.branch)
                            .map_err(|error| WorkError::store(error.to_string()))?;
                    result.push(json!({
                        "project_alias": project_alias,
                        "agent_profile": profile.alias,
                        "branch_name": profile.branch,
                        "branch_scope": scope,
                        "head_commit_sha": null,
                        "fetched_main_sha": null,
                        "fetched_main_at": null,
                        "sync_status": "unknown",
                        "conflict_paths": [],
                        "cache_status": "unknown",
                        "cache_updated_at": null,
                        "last_task_id": null,
                        "last_correlation_id": null,
                        "reservation_status": "idle",
                        "active_scope_kind": null,
                        "active_scope_id": null,
                        "active_root_task_id": null,
                        "active_task_id": null,
                        "active_pr_url": null,
                        "reservation_epoch": 0,
                        "reservation_blocker": null,
                    }));
                }
                if result.len() >= 128 {
                    return Ok(Value::Array(result));
                }
            }
        }
        Ok(Value::Array(result))
    }
}

pub(crate) fn branch_row_dto(row: &tokio_postgres::Row) -> Result<Value, WorkError> {
    let text = |name: &str| -> Result<Option<String>, WorkError> {
        row.try_get(name)
            .map_err(|e| WorkError::store(e.to_string()))
    };
    let stamp = |name: &str| -> Result<Option<String>, WorkError> {
        let value: Option<chrono::DateTime<chrono::Utc>> = row
            .try_get(name)
            .map_err(|e| WorkError::store(e.to_string()))?;
        Ok(value.map(format_ts))
    };
    let uuid = |name: &str| -> Result<Option<String>, WorkError> {
        let value: Option<Uuid> = row
            .try_get(name)
            .map_err(|e| WorkError::store(e.to_string()))?;
        Ok(value.map(|value| value.to_string()))
    };
    let conflicts: Value = row
        .try_get("conflict_paths")
        .map_err(|e| WorkError::store(e.to_string()))?;
    let epoch: i64 = row
        .try_get("reservation_epoch")
        .map_err(|e| WorkError::store(e.to_string()))?;
    Ok(json!({
        "project_alias": text("project_alias")?,
        "agent_profile": text("agent_profile")?,
        "branch_name": text("branch_name")?,
        "branch_scope": text("branch_scope")?,
        "head_commit_sha": text("head_commit_sha")?,
        "fetched_main_sha": text("fetched_main_sha")?,
        "fetched_main_at": stamp("fetched_main_at")?,
        "sync_status": text("sync_status")?,
        "conflict_paths": conflicts,
        "cache_status": text("cache_status")?,
        "cache_updated_at": stamp("cache_updated_at")?,
        "last_task_id": uuid("last_task_id")?,
        "last_correlation_id": uuid("last_correlation_id")?,
        "reservation_status": text("reservation_status")?,
        "active_scope_kind": text("active_scope_kind")?,
        "active_scope_id": uuid("active_scope_id")?,
        "active_root_task_id": uuid("active_root_task_id")?,
        "active_task_id": uuid("active_task_id")?,
        "active_pr_url": text("active_pr_url")?,
        "reservation_epoch": epoch,
        "reservation_blocker": text("reservation_blocker")?,
    }))
}

/// The bridge context catalog (catalog.rs reference data) built
/// from the frozen work config: every allowed project carries
/// every profile; recipes are the resolved per-mode digests.
pub(super) fn bridge_catalog(config: &WorkApiConfig) -> WorkCatalog {
    let projects = config
        .allowed_projects
        .iter()
        .map(|alias| {
            let profiles = config
                .profiles
                .iter()
                .map(|profile| AgentProfile {
                    name: profile.alias.clone(),
                    backend: profile.backend.clone(),
                    model: profile.model.clone(),
                    transport: if profile.is_external() {
                        "external_db".to_string()
                    } else {
                        "native".to_string()
                    },
                    modes: config.allowed_modes.clone(),
                })
                .collect();
            let mut recipes = Vec::new();
            for profile in &config.profiles {
                for mode in &config.allowed_modes {
                    if let Some(recipe) = config.resolve_recipe(&profile.alias, mode) {
                        recipes.push(Recipe {
                            id: format!("{}:{}", profile.alias, mode),
                            digest: recipe.digest.clone(),
                        });
                    }
                }
            }
            let workflow = config.project_workflow(alias).and_then(|policy| {
                policy
                    .snapshot(
                        config,
                        &config.repair_policy,
                        &forge_work::work_config::native_policy_matches,
                    )
                    .ok()
                    .map(|snapshot| forge_work::catalog::WorkflowPolicy {
                        digest: snapshot
                            .get("policy_digest")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        document: snapshot,
                    })
            });
            ProjectCatalog {
                alias: alias.clone(),
                profiles,
                recipes,
                workflow,
            }
        })
        .collect();
    WorkCatalog::new(projects)
}

#[cfg(test)]
#[path = "catalog_test.rs"]
mod tests;
