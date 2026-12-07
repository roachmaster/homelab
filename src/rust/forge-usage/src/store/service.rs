//! Owner-scoped usage read store and coalesced refresh outbox service.

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

use super::model::{
    RefreshOutcome, RejectedError, SnapshotRow, StoreResult, UsageConfig, UsageReadStore,
    UsageStoreError, UsageStorePort, MAX_PROFILES,
};
use crate::provider::iso_from_epoch;
use crate::types::is_counter_str;

fn value_error<T>(message: impl Into<String>) -> StoreResult<T> {
    Err(UsageStoreError::Value(message.into()))
}

fn format_wide_counter(total: &Option<String>) -> StoreResult<Option<String>> {
    match total {
        None => Ok(None),
        Some(value) if value.len() <= 40 => Ok(Some(value.clone())),
        Some(_) => value_error("Accumulated usage counter exceeds 40 decimal digits"),
    }
}

/// Format an epoch-seconds instant the way Python's
/// datetime.isoformat() + Z replacement does (6-digit micros when
/// nonzero).
pub fn format_timestamp(epoch_seconds: f64) -> String {
    let whole = epoch_seconds.floor() as i64;
    let micros = ((epoch_seconds - whole as f64) * 1_000_000.0).round() as i64;
    let (whole, micros) = if micros >= 1_000_000 {
        (whole + 1, micros - 1_000_000)
    } else {
        (whole, micros)
    };
    let base = iso_from_epoch(whole);
    if micros == 0 {
        base
    } else {
        format!("{}.{micros:06}Z", &base[..base.len() - 1])
    }
}

fn clone_allowance(raw: Option<&Value>) -> Value {
    let mut object = Map::new();
    let source = raw.and_then(Value::as_object);
    object.insert(
        "state".into(),
        source
            .and_then(|map| map.get("state"))
            .cloned()
            .unwrap_or_else(|| Value::String("unknown".to_string())),
    );
    object.insert(
        "reason".into(),
        source
            .and_then(|map| map.get("reason"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    object.insert(
        "ordinary_usage_allowed".into(),
        source
            .and_then(|map| map.get("ordinary_usage_allowed"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    let buckets = match source.and_then(|map| map.get("buckets")) {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    object.insert("buckets".into(), Value::Array(buckets));
    Value::Object(object)
}

fn clone_activity(raw: Option<&Value>) -> Value {
    let mut object = Map::new();
    let source = raw.and_then(Value::as_object);
    object.insert(
        "state".into(),
        source
            .and_then(|map| map.get("state"))
            .cloned()
            .unwrap_or_else(|| Value::String("unknown".to_string())),
    );
    object.insert(
        "lifetime_tokens".into(),
        source
            .and_then(|map| map.get("lifetime_tokens"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    let daily = match source.and_then(|map| map.get("daily")) {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    object.insert("daily".into(), Value::Array(daily));
    Value::Object(object)
}

/// Owner- and project-scoped usage read store and coalesced refresh
/// outbox (UsageStore in usage_store.py).
pub struct UsageStore {
    config: UsageConfig,
    port: Arc<dyn UsageStorePort>,
    stale_seconds: i64,
    coalesce_seconds: i64,
}

impl UsageStore {
    pub fn new(
        config: UsageConfig,
        port: Arc<dyn UsageStorePort>,
        stale_seconds: i64,
        coalesce_seconds: i64,
    ) -> Result<UsageStore, String> {
        if stale_seconds < 1 {
            return Err("Invalid stale_seconds".to_string());
        }
        if coalesce_seconds < 0 {
            return Err("Invalid coalesce_seconds".to_string());
        }
        Ok(UsageStore {
            config,
            port,
            stale_seconds,
            coalesce_seconds,
        })
    }

    pub fn owner(&self) -> &str {
        &self.config.owner
    }

    pub fn config(&self) -> &UsageConfig {
        &self.config
    }

    fn require_project(&self, project_alias: &str) -> StoreResult<()> {
        if self
            .config
            .allowed_projects
            .iter()
            .any(|p| p == project_alias)
        {
            Ok(())
        } else {
            Err(RejectedError::new(403, "denied").into())
        }
    }

    fn resolve_profiles(&self, profiles: Option<&[String]>) -> StoreResult<Vec<String>> {
        match profiles {
            None => Ok(self
                .config
                .profiles
                .keys()
                .take(MAX_PROFILES)
                .cloned()
                .collect()),
            Some(profiles) => {
                if profiles.is_empty() || profiles.len() > MAX_PROFILES {
                    return Err(RejectedError::new(400, "invalid_request").into());
                }
                let mut seen = std::collections::HashSet::new();
                let mut resolved = Vec::new();
                for alias in profiles {
                    if !self.config.profiles.contains_key(alias) {
                        return Err(RejectedError::new(403, "denied").into());
                    }
                    if seen.insert(alias.clone()) {
                        resolved.push(alias.clone());
                    }
                }
                Ok(resolved)
            }
        }
    }
}

impl UsageReadStore for UsageStore {
    fn overview(&self, project_alias: &str, profiles: Option<&[String]>) -> StoreResult<Value> {
        self.require_project(project_alias)?;
        let target_profiles = self.resolve_profiles(profiles)?;
        let data = self
            .port
            .overview_data(&self.config.owner, &target_profiles, project_alias)?;
        let db_now = data.db_now;
        let snapshots: BTreeMap<String, &SnapshotRow> = data
            .snapshots
            .iter()
            .map(|row| (row.profile_alias.clone(), row))
            .collect();
        let has_any_readiness = !data.readiness.is_empty();
        let mut fresh_profiles = std::collections::HashSet::new();
        for row in &data.readiness {
            if !row.is_fresh {
                continue;
            }
            if let Some(entries) = row.profiles.as_array() {
                for entry in entries {
                    let Some(entry) = entry.as_object() else {
                        continue;
                    };
                    let Some(alias) = entry.get("alias").and_then(Value::as_str) else {
                        continue;
                    };
                    if let Some(profile) = self.config.profiles.get(alias) {
                        if entry.get("backend").and_then(Value::as_str) == Some(&profile.backend)
                            && entry.get("model").and_then(Value::as_str) == Some(&profile.model)
                        {
                            fresh_profiles.insert(alias.to_string());
                        }
                    }
                }
            }
        }
        let mut active_by_profile: BTreeMap<String, Option<String>> = BTreeMap::new();
        for row in &data.active {
            match active_by_profile.get(&row.agent_profile) {
                None => {
                    active_by_profile.insert(
                        row.agent_profile.clone(),
                        if row.project_alias == project_alias {
                            Some(row.task_id.clone())
                        } else {
                            None
                        },
                    );
                }
                Some(None) if row.project_alias == project_alias => {
                    active_by_profile.insert(row.agent_profile.clone(), Some(row.task_id.clone()));
                }
                _ => {}
            }
        }
        let refresh_pending: std::collections::HashSet<&String> =
            data.refresh_pending.iter().collect();
        #[derive(Default)]
        struct Rollup {
            input: Option<String>,
            output: Option<String>,
            cached: Option<String>,
            total: Option<String>,
            known: i64,
            unknown: i64,
            elapsed_ms: Option<i64>,
        }
        let mut rollups: BTreeMap<String, Rollup> = target_profiles
            .iter()
            .map(|alias| (alias.clone(), Rollup::default()))
            .collect();
        for row in &data.attempts {
            let Some(bucket) = rollups.get_mut(&row.agent_profile) else {
                continue;
            };
            if let (Some(finished), Some(started)) = (row.finished_at, row.started_at) {
                let delta_ms = (((finished - started) * 1000.0) as i64).max(0);
                bucket.elapsed_ms = Some(bucket.elapsed_ms.unwrap_or(0) + delta_ms);
            }
            let counted = row
                .usage_json
                .as_ref()
                .and_then(Value::as_object)
                .filter(|usage| {
                    usage.get("session_provenance").and_then(Value::as_str) == Some("fresh_session")
                        && matches!(
                            usage.get("coverage").and_then(Value::as_str),
                            Some("complete" | "partial")
                        )
                        && [
                            "input_tokens",
                            "output_tokens",
                            "cached_input_tokens",
                            "total_tokens",
                        ]
                        .iter()
                        .any(|key| {
                            usage
                                .get(*key)
                                .and_then(Value::as_str)
                                .is_some_and(is_counter_str)
                        })
                });
            if let Some(usage) = counted {
                bucket.known += 1;
                for (key, slot) in [
                    ("input_tokens", &mut bucket.input),
                    ("output_tokens", &mut bucket.output),
                    ("cached_input_tokens", &mut bucket.cached),
                    ("total_tokens", &mut bucket.total),
                ] {
                    if let Some(raw) = usage.get(key).and_then(Value::as_str) {
                        if is_counter_str(raw) {
                            *slot = Some(match slot.take() {
                                None => raw.to_string(),
                                Some(current) => crate::types::add_decimal(&current, raw),
                            });
                        }
                    }
                }
            } else {
                bucket.unknown += 1;
            }
        }
        let mut providers = Vec::new();
        for alias in &target_profiles {
            let profile = &self.config.profiles[alias];
            let (worker_state, active_task_id) = if let Some(active) = active_by_profile.get(alias)
            {
                ("running", active.clone())
            } else if fresh_profiles.contains(alias) {
                ("idle", None)
            } else if has_any_readiness {
                ("offline", None)
            } else {
                ("unknown", None)
            };
            let (snapshot_state, observed_at, source, version, last_error, allowance, activity) =
                match snapshots.get(alias) {
                    None => (
                        "unknown".to_string(),
                        None,
                        "unobserved".to_string(),
                        "unknown".to_string(),
                        None,
                        clone_allowance(None),
                        clone_activity(None),
                    ),
                    Some(snap) => {
                        let mut state = snap.snapshot_state.clone();
                        if state == "fresh" {
                            if let Some(observed) = snap.observed_at {
                                if db_now - observed > self.stale_seconds as f64 {
                                    state = "stale".to_string();
                                }
                            }
                        }
                        (
                            state,
                            snap.observed_at.map(format_timestamp),
                            snap.source.clone(),
                            snap.version.clone(),
                            snap.last_error.clone(),
                            clone_allowance(Some(&snap.allowance)),
                            clone_activity(Some(&snap.account_activity)),
                        )
                    }
                };
            let rollup = &rollups[alias];
            let mut jobs = Map::new();
            jobs.insert("scope".into(), Value::String("forge_project".to_string()));
            jobs.insert(
                "input_tokens".into(),
                format_wide_counter(&rollup.input)?.map_or(Value::Null, Value::String),
            );
            jobs.insert(
                "output_tokens".into(),
                format_wide_counter(&rollup.output)?.map_or(Value::Null, Value::String),
            );
            jobs.insert(
                "cached_input_tokens".into(),
                format_wide_counter(&rollup.cached)?.map_or(Value::Null, Value::String),
            );
            jobs.insert(
                "total_tokens".into(),
                format_wide_counter(&rollup.total)?.map_or(Value::Null, Value::String),
            );
            jobs.insert("known_attempts".into(), Value::from(rollup.known));
            jobs.insert("unknown_attempts".into(), Value::from(rollup.unknown));
            jobs.insert(
                "elapsed_ms".into(),
                format_wide_counter(&rollup.elapsed_ms.map(|value| value.to_string()))?
                    .map_or(Value::Null, Value::String),
            );
            let mut provider = Map::new();
            provider.insert("alias".into(), Value::String(alias.clone()));
            provider.insert("label".into(), Value::String(profile.label.clone()));
            provider.insert("provider".into(), Value::String(profile.backend.clone()));
            provider.insert("model".into(), Value::String(profile.model.clone()));
            provider.insert(
                "worker_state".into(),
                Value::String(worker_state.to_string()),
            );
            provider.insert(
                "active_task_id".into(),
                active_task_id.map_or(Value::Null, Value::String),
            );
            provider.insert("snapshot_state".into(), Value::String(snapshot_state));
            provider.insert(
                "observed_at".into(),
                observed_at.map_or(Value::Null, Value::String),
            );
            provider.insert("source".into(), Value::String(source));
            provider.insert("version".into(), Value::String(version));
            provider.insert(
                "last_error".into(),
                last_error.map_or(Value::Null, Value::String),
            );
            provider.insert(
                "refresh_pending".into(),
                Value::Bool(refresh_pending.contains(alias)),
            );
            provider.insert("allowance".into(), allowance);
            provider.insert("jobs".into(), Value::Object(jobs));
            provider.insert("account_activity".into(), activity);
            providers.push(Value::Object(provider));
        }
        let mut result = Map::new();
        result.insert(
            "project_alias".into(),
            Value::String(project_alias.to_string()),
        );
        result.insert("providers".into(), Value::Array(providers));
        Ok(Value::Object(result))
    }

    fn request_refresh(
        &self,
        project_alias: &str,
        agent_profile: Option<&str>,
    ) -> StoreResult<Value> {
        self.require_project(project_alias)?;
        let target_profiles: Vec<String> = match agent_profile {
            None => self
                .config
                .profiles
                .keys()
                .take(MAX_PROFILES)
                .cloned()
                .collect(),
            Some(alias) => {
                if !self.config.profiles.contains_key(alias) {
                    return Err(RejectedError::new(403, "denied").into());
                }
                vec![alias.to_string()]
            }
        };
        let outcome = self.port.enqueue_refresh(
            &self.config.owner,
            &target_profiles,
            project_alias,
            self.coalesce_seconds,
        )?;
        let (refresh_id, coalesced) = match outcome {
            RefreshOutcome::Coalesced { refresh_id } => (refresh_id, true),
            RefreshOutcome::Queued { refresh_id } => (refresh_id, false),
        };
        let mut result = Map::new();
        result.insert(
            "project_alias".into(),
            Value::String(project_alias.to_string()),
        );
        result.insert("refresh_id".into(), Value::String(refresh_id));
        result.insert(
            "profiles".into(),
            Value::Array(
                target_profiles
                    .iter()
                    .map(|alias| Value::String(alias.clone()))
                    .collect(),
            ),
        );
        result.insert("coalesced".into(), Value::Bool(coalesced));
        Ok(Value::Object(result))
    }
}
