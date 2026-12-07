//! portal_release_actor.py). State, plans and jobs are JSON values,
//! exactly as the durable state.json holds them.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::portal_release_actor::config::{
    canonical, decode, read_root, sha, ActorConfig, CORE, POLICY, STARTUP_IDENTITY_SECONDS, UNIT,
};

use super::*;

pub(super) fn collect_directories(root: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !path.is_symlink() {
                out.push(path.clone());
                collect_directories(&path, out);
            }
        }
    }
}

impl PortalReleaseActor {
    pub(super) fn observe_target(
        &mut self,
        directory: &Path,
        state: &mut Map<String, Value>,
    ) -> Option<Map<String, Value>> {
        let started = state.get("startup_started_at").and_then(Value::as_f64);
        let deadline = state.get("startup_deadline_at").and_then(Value::as_f64);
        let now = (self.clock)();
        let valid_window = match (started, deadline) {
            (Some(started), Some(deadline)) => {
                started > 0.0
                    && started <= deadline
                    && deadline - started <= STARTUP_IDENTITY_SECONDS
                    && started <= now
                    && now < deadline
            }
            _ => false,
        };
        let local_deadline = (self.monotonic)()
            + if valid_window {
                deadline.unwrap() - now
            } else {
                0.0
            };
        let target = PathBuf::from(get_str(&Value::Object(state.clone()), "release").unwrap_or(""))
            .join("bin/forge-ide-web-host")
            .to_string_lossy()
            .into_owned();
        loop {
            let current = match self.current() {
                Ok(current) => current,
                Err(_) => {
                    let _ = self.diagnostic(directory, state, "startup_identity_read_failed");
                    return None;
                }
            };
            if current.get("binary").and_then(Value::as_str) != Some(target.as_str())
                || current.get("config").and_then(Value::as_str)
                    != get_str(&Value::Object(state.clone()), "live_config")
            {
                let _ = self.diagnostic(directory, state, "startup_command_mismatch");
                return None;
            }
            if current.get("override_sha256") != state.get("target_override_sha256")
                || current.get("config_sha256") != state.get("live_config_sha256")
            {
                let _ = self.diagnostic(directory, state, "startup_config_mismatch");
                return None;
            }
            if current.get("process_binary").and_then(Value::as_str) == Some(target.as_str()) {
                return Some(current);
            }
            let process_binary = current
                .get("process_binary")
                .cloned()
                .unwrap_or(Value::Null);
            let transient = current.get("service_type").and_then(Value::as_str) == Some("simple")
                && matches!(
                    current.get("active_state").and_then(Value::as_str),
                    Some("active" | "activating")
                )
                && matches!(
                    current.get("sub_state").and_then(Value::as_str),
                    Some("running" | "start" | "start-pre" | "start-post")
                )
                && (matches!(
                    process_binary.as_str(),
                    Some("/usr/lib/systemd/systemd-executor" | "/lib/systemd/systemd-executor")
                ) || (process_binary.is_null()
                    && current.get("startup_job") == Some(&Value::Bool(true))));
            if !transient {
                let _ = self.diagnostic(directory, state, "startup_process_mismatch");
                return None;
            }
            let now = (self.clock)();
            if !valid_window
                || now < started.unwrap_or(0.0)
                || now >= deadline.unwrap_or(0.0)
                || (self.monotonic)() >= local_deadline
            {
                let _ = self.diagnostic(directory, state, "startup_identity_timeout");
                return None;
            }
            if state
                .get("activation_diagnostic_stage")
                .and_then(Value::as_str)
                != Some("startup_identity_pending")
            {
                let _ = self.diagnostic(directory, state, "startup_identity_pending");
            }
            let wait = (deadline.unwrap() - now)
                .min(local_deadline - (self.monotonic)())
                .min(0.05);
            (self.sleep)(wait.max(0.0));
        }
    }

    pub fn activate(&mut self, job: &Value, public: &Value) -> Result<Map<String, Value>, String> {
        let (directory, mut state) = self.load(job, public)?;
        if let Some(outcome) = state.get("outcome") {
            return Ok(map_of(outcome));
        }
        if get_str(&Value::Object(state.clone()), "phase") != Some("prepared") {
            return self.reconcile(job, public);
        }
        if self.system.main_head(&self.config)? != get_str(job, "commit_sha").unwrap_or("") {
            return self.receipt(
                &directory,
                &mut state,
                "superseded",
                ReceiptEvidence {
                    health: false,
                    rollback: false,
                    entry: false,
                },
                "Main advanced; the previous release was retained.",
            );
        }
        let current = self.current()?;
        let before = map_of(state.get("before").unwrap_or(&Value::Null));
        if current.get("override_sha256") != before.get("override_sha256")
            || current.get("config_sha256") != before.get("config_sha256")
        {
            return Err("Portal changed after preparation".to_string());
        }
        let live_config = get_str(&Value::Object(state.clone()), "live_config")
            .unwrap_or("")
            .to_string();
        if sha(&(self.read)(Path::new(&live_config), 0)?)
            != get_str(&Value::Object(state.clone()), "live_config_sha256").unwrap_or("")
        {
            return Err("Prepared live configuration changed".to_string());
        }
        let plan_sha = state
            .get("plan")
            .and_then(|plan| plan.get("plan_sha256"))
            .and_then(Value::as_str)
            .map(str::to_string);
        self.authorize(job, true, plan_sha.as_deref())?;
        let release = get_str(&Value::Object(state.clone()), "release")
            .unwrap_or("")
            .to_string();
        let command = format!(
            "{} serve --config {}",
            PathBuf::from(&release)
                .join("bin/forge-ide-web-host")
                .display(),
            live_config
        );
        let override_text = format!("[Service]\nExecStart=\nExecStart={command}\n");
        let now = (self.clock)();
        state.insert("phase".to_string(), Value::String("activating".to_string()));
        state.insert(
            "target_override_sha256".to_string(),
            Value::String(sha(override_text.as_bytes())),
        );
        state.insert("restart_requested".to_string(), json!(true));
        state.insert("startup_started_at".to_string(), json!(now));
        state.insert(
            "startup_deadline_at".to_string(),
            json!(now + STARTUP_IDENTITY_SECONDS),
        );
        state.insert(
            "activation_diagnostic_stage".to_string(),
            Value::String("activation_intent".to_string()),
        );
        self.save(&directory, &state)?;
        let activation = (|| -> Result<(), String> {
            (self.write)(
                &self.config.override_path,
                override_text.as_bytes(),
                0o644,
                0,
            )?;
            self.diagnostic(&directory, &mut state, "service_reload")?;
            self.system.reload()?;
            self.diagnostic(&directory, &mut state, "service_restart")?;
            self.system.restart()?;
            Ok(())
        })();
        if activation.is_err() {
            let _ = self.diagnostic(&directory, &mut state, "activation_call_failed");
            return self.rollback(job, public);
        }
        self.reconcile(job, public)
    }

    pub fn reconcile(&mut self, job: &Value, public: &Value) -> Result<Map<String, Value>, String> {
        let (directory, mut state) = self.load(job, public)?;
        if let Some(outcome) = state.get("outcome") {
            return Ok(map_of(outcome));
        }
        let phase = get_str(&Value::Object(state.clone()), "phase")
            .unwrap_or("")
            .to_string();
        if matches!(phase.as_str(), "staging" | "candidate") {
            if self.authorize(job, true, None).is_err() {
                let release_id = get_str(job, "release_id").unwrap_or("").to_string();
                let _ = self.system.candidate_stop(&release_id);
                return self.rollback(job, public);
            }
            let (packet, _, _) = self.proof(job)?;
            let _ = self
                .system
                .candidate_stop(get_str(job, "release_id").unwrap_or(""));
            return self.finish_stage(&directory, &mut state, &packet);
        }
        if phase == "prepared" {
            if self.authorize(job, true, None).is_err() {
                return self.rollback(job, public);
            }
            return Ok(
                json!({"status": "planned", "plan": state.get("plan").cloned().unwrap_or(Value::Null)})
                    .as_object()
                    .unwrap()
                    .clone(),
            );
        }
        if phase == "rolling_back" {
            return self.rollback(job, public);
        }
        if let Some(current) = self.observe_target(&directory, &mut state) {
            let health = (|| -> Result<(), String> {
                self.diagnostic(&directory, &mut state, "live_health")?;
                let value = map_of(current.get("value").unwrap_or(&Value::Null));
                let inventory = state.get("inventory").cloned().unwrap_or(Value::Null);
                self.live_health(&value, &inventory)
            })();
            if health.is_ok() {
                return self.receipt(
                    &directory,
                    &mut state,
                    "deployed",
                    ReceiptEvidence {
                        health: true,
                        rollback: false,
                        entry: true,
                    },
                    "Exact verified main is active; portal health and admission passed.",
                );
            }
            let _ = self.diagnostic(&directory, &mut state, "live_health_failed");
            return self.rollback(job, public);
        }
        self.rollback(job, public)
    }

    pub fn rollback(&mut self, job: &Value, public: &Value) -> Result<Map<String, Value>, String> {
        let (directory, mut state) = self.load(job, public)?;
        if let Some(outcome) = state.get("outcome") {
            return Ok(map_of(outcome));
        }
        let before = map_of(state.get("before").unwrap_or(&Value::Null));
        let current = self.system.current()?;
        let release_binary =
            PathBuf::from(get_str(&Value::Object(state.clone()), "release").unwrap_or(""))
                .join("bin/forge-ide-web-host")
                .to_string_lossy()
                .into_owned();
        let live_config = get_str(&Value::Object(state.clone()), "live_config")
            .unwrap_or("")
            .to_string();
        let binary = current.get("binary").and_then(Value::as_str).unwrap_or("");
        let config_now = current.get("config").and_then(Value::as_str).unwrap_or("");
        if (binary != before.get("binary").and_then(Value::as_str).unwrap_or("")
            && binary != release_binary)
            || (config_now != before.get("config").and_then(Value::as_str).unwrap_or("")
                && config_now != live_config.as_str())
        {
            return Err("Unrelated portal change prevents automatic rollback".to_string());
        }
        state.insert(
            "phase".to_string(),
            Value::String("rolling_back".to_string()),
        );
        self.save(&directory, &state)?;
        let override_text = before
            .get("override")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        (self.write)(
            &self.config.override_path,
            override_text.as_bytes(),
            0o644,
            0,
        )?;
        self.system.reload()?;
        let pending = |state: &Map<String, Value>, summary: &str, operator_required: bool| {
            let mut receipt = map_of(state.get("plan").unwrap_or(&Value::Null));
            receipt.insert("unit".to_string(), Value::String(UNIT.to_string()));
            receipt.insert("health_confirmed".to_string(), json!(false));
            receipt.insert("cleanup_confirmed".to_string(), json!(false));
            receipt.insert("entry_bridge_confirmed".to_string(), json!(false));
            receipt.insert("rollback_confirmed".to_string(), json!(false));
            receipt.insert("operator_required".to_string(), json!(operator_required));
            json!({"status": "pending", "receipt": receipt, "summary": summary})
                .as_object()
                .unwrap()
                .clone()
        };
        if self.system.restart_pending()? {
            return Ok(pending(
                &state,
                "Reconciling the active portal systemd job before rollback proof.",
                false,
            ));
        }
        let current = self.system.current()?;
        if current.get("process_binary") != before.get("binary") {
            let attempts = match state.get("rollback_restart_attempts") {
                Some(value) if value.is_i64() => value.as_i64().unwrap(),
                _ => {
                    if state.get("rollback_restart_requested") == Some(&Value::Bool(true)) {
                        1
                    } else {
                        0
                    }
                }
            };
            if !(0..=crate::portal_release_actor::config::ROLLBACK_RESTART_LIMIT)
                .contains(&attempts)
            {
                return Err("Invalid rollback restart budget".to_string());
            }
            if attempts == crate::portal_release_actor::config::ROLLBACK_RESTART_LIMIT {
                return Ok(pending(
                    &state,
                    "Rollback restart budget exhausted; operator recovery is required.",
                    true,
                ));
            }
            state.insert("rollback_restart_requested".to_string(), json!(true));
            state.insert("rollback_restart_attempts".to_string(), json!(attempts + 1));
            self.save(&directory, &state)?;
            self.system.restart()?;
        }
        if self.system.restart_pending()? {
            return Ok(pending(
                &state,
                "Reconciling the requested rollback systemd job.",
                false,
            ));
        }
        let restored = self.system.current()?;
        if restored.get("binary") != before.get("binary")
            || restored.get("config") != before.get("config")
            || restored.get("process_binary") != before.get("binary")
        {
            return Ok(pending(
                &state,
                "The previous portal process has not been confirmed yet.",
                false,
            ));
        }
        let old_assets = PathBuf::from(
            before
                .get("value")
                .and_then(|value| get_str(value, "assets"))
                .unwrap_or(""),
        );
        let mut inventory = Map::new();
        for name in CORE {
            let raw = (self.read)(&old_assets.join(name), 8 * 1024 * 1024)?;
            inventory.insert(format!("assets/{name}"), json!({"sha256": sha(&raw)}));
        }
        let before_value = map_of(before.get("value").unwrap_or(&Value::Null));
        self.live_health(&before_value, &Value::Object(inventory))?;
        self.receipt(
            &directory,
            &mut state,
            "failed",
            ReceiptEvidence {
                health: true,
                rollback: true,
                entry: true,
            },
            "Release failed; the previous healthy portal was restored.",
        )
    }

    pub(super) fn unstaged_failure(&mut self, job: &Value) -> Result<Map<String, Value>, String> {
        let (directory, _) = self.paths(job);
        let current = self.current()?;
        let assets = PathBuf::from(
            current
                .get("value")
                .and_then(|value| get_str(value, "assets"))
                .unwrap_or(""),
        );
        let mut inventory = Map::new();
        for name in CORE {
            let raw = (self.read)(&assets.join(name), 8 * 1024 * 1024)?;
            inventory.insert(format!("assets/{name}"), json!({"sha256": sha(&raw)}));
        }
        let current_value = map_of(current.get("value").unwrap_or(&Value::Null));
        self.live_health(&current_value, &Value::Object(inventory))?;
        let mut body = Map::new();
        body.insert("version".to_string(), json!(1));
        body.insert("policy".to_string(), Value::String(POLICY.to_string()));
        body.insert("job".to_string(), job.clone());
        body.insert("unit".to_string(), Value::String(UNIT.to_string()));
        body.insert("status".to_string(), Value::String("failed".to_string()));
        body.insert("health_confirmed".to_string(), json!(true));
        body.insert("cleanup_confirmed".to_string(), json!(true));
        body.insert("rollback_confirmed".to_string(), json!(true));
        body.insert("entry_bridge_confirmed".to_string(), json!(true));
        body.insert("activation_started".to_string(), json!(false));
        body.insert("process_started".to_string(), json!(false));
        let mut raw = canonical(&Value::Object(body));
        raw.push(b'\n');
        (self.write)(&directory.join("activation.json"), &raw, 0o600, 0)?;
        let mut receipt = map_of(job);
        receipt.insert("version".to_string(), json!(1));
        receipt.insert("policy".to_string(), Value::String(POLICY.to_string()));
        receipt.insert("unit".to_string(), Value::String(UNIT.to_string()));
        receipt.insert("health_confirmed".to_string(), json!(true));
        receipt.insert("cleanup_confirmed".to_string(), json!(true));
        receipt.insert("rollback_confirmed".to_string(), json!(true));
        receipt.insert("entry_bridge_confirmed".to_string(), json!(true));
        receipt.insert("process_started".to_string(), json!(false));
        receipt.insert(
            "activation_receipt_sha256".to_string(),
            Value::String(sha(&raw)),
        );
        let outcome = json!({
            "status": "failed",
            "receipt": receipt,
            "summary": "Release stopped before a plan was sealed; the existing healthy portal was retained.",
        });
        let mut state = Map::new();
        state.insert("job".to_string(), job.clone());
        state.insert("phase".to_string(), Value::String("failed".to_string()));
        state.insert("outcome".to_string(), outcome.clone());
        self.save(&directory, &state)?;
        Ok(map_of(&outcome))
    }

    pub fn invoke(
        &mut self,
        action: &str,
        job: &Value,
        public: Option<&Value>,
        authority: Option<&Value>,
    ) -> Result<Map<String, Value>, String> {
        let job_map = self.job(job)?;
        let job = Value::Object(job_map);
        if !matches!(action, "plan" | "activate" | "reconcile" | "rollback") {
            return Err("Unknown release action".to_string());
        }
        let authority = authority.ok_or("Private release lease required")?;
        let authority_object = authority
            .as_object()
            .ok_or("Private release lease required")?;
        let generation = authority_object.get("generation");
        let lease = authority_object.get("lease_token").and_then(Value::as_str);
        if authority_object.len() != 2
            || !generation.map(Value::is_i64).unwrap_or(false)
            || !(1..=100_000).contains(&generation.and_then(Value::as_i64).unwrap_or(0))
            || lease.map(is_canonical_uuid) != Some(true)
        {
            return Err("Private release lease required".to_string());
        }
        self.authority = Some(authority.clone());
        let start = matches!(action, "plan" | "activate");
        if self.authorize(&job, start, None).is_err() {
            if action != "plan" {
                return Err("Release lease or capability is no longer current".to_string());
            }
            self.authorize(&job, false, None)?;
            let (directory, _) = self.paths(&job);
            let path = directory.join("state.json");
            if !path.exists() {
                return self.unstaged_failure(&job);
            }
            let state = map_of(&decode(&(self.read)(&path, 0)?)?);
            if state.get("job") != Some(&job) {
                return Err("Release cleanup identity conflict".to_string());
            }
            if let Some(outcome) = state.get("outcome") {
                return Ok(map_of(outcome));
            }
            if matches!(
                get_str(&Value::Object(state.clone()), "phase"),
                Some("staging" | "candidate")
            ) {
                let _ = self
                    .system
                    .candidate_stop(get_str(&job, "release_id").unwrap_or(""));
            }
            let plan = state.get("plan").cloned().unwrap_or(Value::Null);
            return self.rollback(&job, &plan);
        }
        if action == "plan" {
            if public.is_some() {
                return Err("A release plan is Root-owned".to_string());
            }
            return self.plan(&job);
        }
        let mut public = public.cloned();
        if action == "reconcile" && public.is_none() {
            let (directory, _) = self.paths(&job);
            let path = directory.join("state.json");
            if !path.exists() {
                return self.unstaged_failure(&job);
            }
            let state = map_of(&decode(&(self.read)(&path, 0)?)?);
            if state.get("job") != Some(&job) {
                return Err("Release reconciliation identity conflict".to_string());
            }
            if let Some(outcome) = state.get("outcome") {
                return Ok(map_of(outcome));
            }
            public = state.get("plan").cloned();
        }
        let public = public.ok_or("Frozen release plan required")?;
        if !public.is_object() {
            return Err("Frozen release plan required".to_string());
        }
        match action {
            "activate" => self.activate(&job, &public),
            "reconcile" => self.reconcile(&job, &public),
            "rollback" => self.rollback(&job, &public),
            _ => unreachable!(),
        }
    }
}

impl ActorFactory {
    pub fn new() -> Result<ActorFactory, String> {
        Ok(ActorFactory {
            config_path: PathBuf::from(crate::portal_release_actor::config::CONFIG_PATH),
        })
    }

    pub fn create(&self) -> Result<PortalReleaseActor, String> {
        if self.config_path != Path::new(crate::portal_release_actor::config::CONFIG_PATH) {
            return Err("Actor configuration is fixed".to_string());
        }
        let config = ActorConfig::parse(&decode(&read_root(&self.config_path, 0)?)?)?;
        Ok(PortalReleaseActor::new(
            config,
            Box::new(crate::portal_release_actor::system::SubprocessSystem),
        ))
    }
}

impl Default for ActorFactory {
    fn default() -> Self {
        ActorFactory::new().expect("fixed path")
    }
}
