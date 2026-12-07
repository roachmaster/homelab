use serde_json::{json, Value};

use forge_ci_common::events::{JenkinsEventEmit, JenkinsEventEmitParams};

use std::path::Path;

use forge_ci_common::store::JenkinsStoreError;

use super::producer_history::*;
use super::producer_progress::ProgressState;
use super::*;

/// Convert a persisted payload dict into a validated emit DTO
/// (JenkinsEventEmit(**payload)); unknown keys are rejected, as the
/// Python constructor rejects them.
pub(super) fn payload_to_emit(
    payload: &serde_json::Map<String, Value>,
) -> Result<JenkinsEventEmit, String> {
    let mut params = JenkinsEventEmitParams::default();
    for (key, value) in payload {
        match key.as_str() {
            "project_alias" => {
                params.project_alias = value.as_str().unwrap_or_default().to_string()
            }
            "jenkins_instance" => {
                params.jenkins_instance = value.as_str().unwrap_or_default().to_string()
            }
            "job_name" => params.job_name = value.as_str().unwrap_or_default().to_string(),
            "delivery_id" => params.delivery_id = value.as_str().unwrap_or_default().to_string(),
            "event_kind" => params.event_kind = value.as_str().unwrap_or_default().to_string(),
            "occurred_at" => params.occurred_at = value.as_str().unwrap_or_default().to_string(),
            "summary" => params.summary = value.as_str().unwrap_or_default().to_string(),
            "queue_id" => params.queue_id = value.as_i64(),
            "build_number" => params.build_number = value.as_i64(),
            "commit_sha" => params.commit_sha = value.as_str().map(str::to_string),
            "branch" => params.branch = value.as_str().map(str::to_string),
            "build_result" => params.build_result = value.as_str().map(str::to_string),
            "stage_name" => params.stage_name = value.as_str().map(str::to_string),
            "stage_status" => params.stage_status = value.as_str().map(str::to_string),
            "duration_ms" => params.duration_ms = value.as_i64(),
            "build_url" => params.build_url = value.as_str().map(str::to_string),
            "correlation_id" => params.correlation_id = value.as_str().map(str::to_string),
            "actor" => params.actor = value.as_str().map(str::to_string),
            "backfilled" => params.backfilled = value.as_bool().unwrap_or(false),
            "reconciled" => params.reconciled = value.as_bool().unwrap_or(false),
            "completion_time_estimated" => {
                params.completion_time_estimated = value.as_bool().unwrap_or(false)
            }
            "started_at" => params.started_at = value.as_str().map(str::to_string),
            "action_id" => params.action_id = value.as_str().map(str::to_string),
            "branch_scope" => params.branch_scope = value.as_str().map(str::to_string),
            other => return Err(format!("unexpected payload field: {other}")),
        }
    }
    JenkinsEventEmit::create(params)
}

impl LifecycleProducer {
    pub(super) fn backoff_delay(intent: &serde_json::Map<String, Value>) -> i64 {
        let attempts = intent
            .get("attempt_count")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        if attempts <= 0 {
            return 0;
        }
        std::cmp::min(
            BACKOFF_BASE_SECONDS * BACKOFF_MULTIPLIER.pow((attempts - 1) as u32),
            BACKOFF_CAP_SECONDS,
        )
    }

    pub(super) fn intent_due(&self, intent: &serde_json::Map<String, Value>, now: f64) -> bool {
        if let Some(created) = parse_iso_epoch(intent.get("created_at")) {
            if now - created > MAX_INTENT_AGE_SECONDS {
                return false;
            }
        }
        let Some(last) = parse_iso_epoch(intent.get("last_attempt_at")) else {
            return true;
        };
        now - last >= Self::backoff_delay(intent) as f64
    }

    /// Attempt one pending intent; returns true when delivered. A 409
    /// idempotency_conflict escalates the intent (never retried);
    /// every other failure records the attempt and backs off. For a
    /// stage start, the intent is removed only once the progress
    /// offset has advanced past its record.
    pub(super) fn emit_intent(
        &mut self,
        directory: &Path,
        delivery_id: &str,
        intent: &serde_json::Map<String, Value>,
        progress_state: &ProgressState,
    ) -> bool {
        let now = self.now();
        let Some(payload) = intent.get("payload").and_then(Value::as_object) else {
            // No payload: dropped from delivery, left in place.
            return false;
        };
        let payload = payload.clone();
        let event = match payload_to_emit(&payload) {
            Ok(event) => event,
            Err(_) => {
                self.record_attempt(directory, delivery_id, now);
                return false;
            }
        };
        let result = match self.store.emit(&event) {
            Ok(result) => result,
            Err(JenkinsStoreError::Rejected {
                status: 409,
                ref code,
            }) if code == "idempotency_conflict" => {
                let mut intents = self.load_state(directory, INTENTS_FILE);
                if let Some(current) = intents.get_mut(delivery_id).and_then(Value::as_object_mut) {
                    current.insert("undeliverable".to_string(), json!(true));
                    current.insert(
                        "undeliverable_reason".to_string(),
                        json!("idempotency_conflict"),
                    );
                }
                self.save_state(directory, INTENTS_FILE, &intents);
                return false;
            }
            Err(_) => {
                self.record_attempt(directory, delivery_id, now);
                return false;
            }
        };
        let mut emitted = self.load_state(directory, EMITTED_FILE);
        let mut entry = serde_json::Map::new();
        entry.insert(
            "occurred_at".to_string(),
            payload.get("occurred_at").cloned().unwrap_or(Value::Null),
        );
        entry.insert(
            "payload_sha256".to_string(),
            result.get("payload_sha256").cloned().unwrap_or(Value::Null),
        );
        emitted.insert(delivery_id.to_string(), Value::Object(entry));
        self.save_state(directory, EMITTED_FILE, &emitted);
        if let Some(record_offset) = intent.get("progress_record_offset").and_then(Value::as_i64) {
            if progress_state.offset <= record_offset {
                // The progress offset has not advanced past this start
                // record yet; keep the intent until it does.
                return true;
            }
        }
        let mut intents = self.load_state(directory, INTENTS_FILE);
        intents.remove(delivery_id);
        self.save_state(directory, INTENTS_FILE, &intents);
        true
    }

    pub(super) fn record_attempt(&self, directory: &Path, delivery_id: &str, now: f64) {
        let mut intents = self.load_state(directory, INTENTS_FILE);
        let Some(current) = intents.get_mut(delivery_id).and_then(Value::as_object_mut) else {
            return;
        };
        let attempts = current
            .get("attempt_count")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        current.insert("attempt_count".to_string(), json!(attempts + 1));
        current.insert("last_attempt_at".to_string(), json!(iso_from_epoch(now)));
        self.save_state(directory, INTENTS_FILE, &intents);
    }

    /// Retry every due pending intent; escalate intents older than 24h.
    pub(super) fn drain_intents(&mut self, directory: &Path) {
        let now = self.now();
        let mut intents = self.load_state(directory, INTENTS_FILE);
        if intents.is_empty() {
            return;
        }
        let progress_state =
            ProgressState::from_value(&self.load_state(directory, PROGRESS_STATE_FILE));
        let mut changed = false;
        let snapshot: Vec<(String, Value)> = intents
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        for (delivery_id, intent) in &snapshot {
            let Some(intent_object) = intent.as_object() else {
                continue;
            };
            if intent_object.get("undeliverable").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            if let Some(created) = parse_iso_epoch(intent_object.get("created_at")) {
                if now - created > MAX_INTENT_AGE_SECONDS {
                    if let Some(current) =
                        intents.get_mut(delivery_id).and_then(Value::as_object_mut)
                    {
                        current.insert("undeliverable".to_string(), json!(true));
                        current.insert(
                            "undeliverable_reason".to_string(),
                            json!("max_age_exceeded"),
                        );
                    }
                    changed = true;
                    continue;
                }
            }
            if !self.intent_due(intent_object, now) {
                continue;
            }
            self.emit_intent(directory, delivery_id, intent_object, &progress_state);
        }
        if changed {
            self.save_state(directory, INTENTS_FILE, &intents);
        }
    }

    /// Re-create intents for the expected event set from durable
    /// state: lifecycle history payloads, eligible reconciliation
    /// decisions, and undelivered stage starts already held as
    /// intents. observation.json is never a reconstruction source.
    pub(super) fn reconstruct(&self, directory: &Path, binding: &Value) {
        let action_id = binding
            .get("request")
            .and_then(|request| request.get("action_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mut expected: Vec<(String, serde_json::Map<String, Value>)> = Vec::new();
        for record in read_history(directory) {
            let Some(payload) = record.get("payload").and_then(Value::as_object) else {
                continue;
            };
            let Some(kind) = payload.get("event_kind").and_then(Value::as_str) else {
                continue;
            };
            if !LIFECYCLE_KINDS.contains(&kind) {
                continue;
            }
            expected.push((
                producer_lifecycle_delivery_id(&action_id, kind),
                payload.clone(),
            ));
        }
        let decisions = self.load_state(directory, RECONCILIATION_FILE);
        for (key, decision) in &decisions {
            let Some(decision) = decision.as_object() else {
                continue;
            };
            if decision.get("outcome").and_then(Value::as_str) != Some("eligible") {
                continue;
            }
            let Some(payload) = decision.get("payload").and_then(Value::as_object) else {
                continue;
            };
            let Ok(index) = key.parse::<i64>() else {
                continue;
            };
            expected.push((
                producer_stage_delivery_id(&action_id, STAGE_COMPLETED, index),
                payload.clone(),
            ));
        }
        let intents = self.load_state(directory, INTENTS_FILE);
        let emitted = self.load_state(directory, EMITTED_FILE);
        for (delivery_id, payload) in &expected {
            if emitted.contains_key(delivery_id) || intents.contains_key(delivery_id) {
                continue;
            }
            self.create_intent(directory, delivery_id, payload, None);
        }
    }

    // -- entry points ---------------------------------------------------------

    /// Process one binding: observe, tail progress, reconcile, drain.
    /// Returns true when the binding was processed. A live observation
    /// is validated against the journal; a mismatching observation is
    /// ignored (the drain still runs). With no live observation, the
    /// binding's observation.json is used if present.
    pub fn process_action(
        &mut self,
        action_id: &str,
        binding: Option<Value>,
        observation: Option<Value>,
    ) -> bool {
        // Python guards this with a lock for its threaded callers;
        // here &mut self serializes access by construction.
        self.process_action_locked(action_id, binding, observation)
    }

    pub(super) fn process_action_locked(
        &mut self,
        action_id: &str,
        binding: Option<Value>,
        observation: Option<Value>,
    ) -> bool {
        let directory = self.directory(action_id);
        let is_real_dir = std::fs::metadata(&directory)
            .map(|meta| meta.is_dir())
            .unwrap_or(false)
            && !std::fs::symlink_metadata(&directory)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(true);
        if !is_real_dir {
            return false;
        }
        let binding = match binding {
            Some(binding) if binding.is_object() => binding,
            Some(_) => return false,
            None => match self.read_binding(&directory, action_id) {
                Some(binding) => binding,
                None => return false,
            },
        };
        let journal = self.read_journal(&directory);
        if journal.is_empty() {
            return false;
        }
        if self.identity(&binding, &journal).is_none() {
            return false;
        }
        let now = self.now();
        let live = observation.is_some();
        let observation = match observation {
            Some(observation) => Some(observation),
            None => self.read_observation(&directory),
        };
        let source = if live { "poll" } else { "reconcile" };
        // The submitted record anchors the submission on first sight.
        self.init_history(&directory, &journal);
        // Drain first: deliver what is already decided before new work.
        self.drain_intents(&directory);
        if let Some(observation) = &observation {
            if !self.observation_matches_journal(&journal, observation) {
                return true;
            }
        }
        if let Some(state) = self.lifecycle_state(observation.as_ref()) {
            self.advance_history(
                &directory,
                &binding,
                &journal,
                observation.as_ref(),
                (state, source),
                now,
            );
        }
        self.tail_progress(&directory, &binding, &journal, now);
        // A terminal observation (live or from disk) reconciles stages.
        if let Some(observation) = &observation {
            if matches!(
                observation.get("status").and_then(Value::as_str),
                Some("passed") | Some("failed")
            ) {
                self.terminal_reconcile(&directory, &binding, &journal, Some(observation), now);
            }
        }
        self.reconstruct(&directory, &binding);
        self.drain_intents(&directory);
        true
    }

    /// Sweep every binding directory: reconstruct and retry deliveries.
    pub fn drain_all(&mut self) {
        let actions_root = self.config.state_root.join("actions");
        let Ok(entries) = std::fs::read_dir(&actions_root) else {
            return;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        for name in names {
            let path = actions_root.join(&name);
            let is_real_dir = std::fs::metadata(&path)
                .map(|meta| meta.is_dir())
                .unwrap_or(false)
                && !std::fs::symlink_metadata(&path)
                    .map(|meta| meta.file_type().is_symlink())
                    .unwrap_or(true);
            if !is_real_dir {
                continue;
            }
            // One bad binding must not stop the sweep; the port's
            // failure paths already collapse to false/None.
            self.process_action(&name, None, None);
        }
    }
}
