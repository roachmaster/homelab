use std::path::Path;

use serde_json::{json, Value};

use super::contracts::{
    map_build_result, producer_lifecycle_delivery_id, EMITTED_FILE, INTENTS_FILE, LIFECYCLE_ORDER,
    PRODUCER_ACTOR,
};
use super::producer::{LifecycleProducer, ProducerIdentity};
use super::state_files::{append_history, display_value, read_history};
use super::time_format::iso_from_epoch;

impl LifecycleProducer {
    // -- observation handling ----------------------------------------------

    /// Check a live observation against the journaled binding: a
    /// journaled build_number or queue_id that disagrees excludes the
    /// observation; a missing value on either side is not a mismatch.
    pub(in crate::publication::jenkins_lifecycle) fn observation_matches_journal(
        &self,
        journal: &serde_json::Map<String, Value>,
        observation: &Value,
    ) -> bool {
        let Some(observation) = observation.as_object() else {
            return true;
        };
        let Some(receipt) = observation.get("receipt").and_then(Value::as_object) else {
            return true;
        };
        for key in ["build_number", "queue_id"] {
            let journal_value = journal.get(key);
            let receipt_value = receipt.get(key);
            if let (Some(journal_value), Some(receipt_value)) = (journal_value, receipt_value) {
                if !journal_value.is_null()
                    && !receipt_value.is_null()
                    && journal_value != receipt_value
                {
                    return false;
                }
            }
        }
        true
    }

    /// Derive the lifecycle state from a verify() result, or None.
    pub(in crate::publication::jenkins_lifecycle) fn lifecycle_state(
        &self,
        observation: Option<&Value>,
    ) -> Option<&'static str> {
        let observation = observation?.as_object()?;
        let receipt = observation.get("receipt")?.as_object()?;
        if matches!(
            observation.get("status").and_then(Value::as_str),
            Some("passed") | Some("failed")
        ) {
            return Some("finished");
        }
        if receipt
            .get("build_number")
            .is_some_and(|value| !value.is_null())
        {
            return Some("building");
        }
        if receipt
            .get("queue_id")
            .is_some_and(|value| !value.is_null())
        {
            return Some("queued");
        }
        None
    }

    /// Build the complete event payload for one lifecycle transition.
    /// The summary derives from the payload's own fields, so a retried
    /// emission of the persisted payload reproduces the same digest.
    pub(in crate::publication::jenkins_lifecycle) fn lifecycle_payload(
        &self,
        identity: &ProducerIdentity,
        kind: &str,
        occurred_at: &str,
        build: (Option<&Value>, Option<&Value>, Option<&str>),
        backfilled: bool,
    ) -> serde_json::Map<String, Value> {
        let (build_number, queue_id, build_result) = build;
        let summary = if kind == "build_queued" {
            format!(
                "Build queued as queue entry {}",
                queue_id
                    .map(display_value)
                    .unwrap_or_else(|| "None".to_string())
            )
        } else if kind == "build_started" {
            format!(
                "Build #{} started",
                build_number
                    .map(display_value)
                    .unwrap_or_else(|| "None".to_string())
            )
        } else {
            format!(
                "Build #{} completed: {}",
                build_number
                    .map(display_value)
                    .unwrap_or_else(|| "None".to_string()),
                build_result.unwrap_or("None")
            )
        };
        let correlation = identity
            .correlation_id
            .as_ref()
            .map(display_value)
            .unwrap_or_else(|| "None".to_string());
        let mut payload = serde_json::Map::new();
        payload.insert("event_kind".to_string(), json!(kind));
        payload.insert(
            "delivery_id".to_string(),
            json!(producer_lifecycle_delivery_id(&correlation, kind)),
        );
        payload.insert(
            "project_alias".to_string(),
            identity.project_alias.clone().unwrap_or(Value::Null),
        );
        payload.insert(
            "jenkins_instance".to_string(),
            json!(identity.jenkins_instance),
        );
        payload.insert(
            "job_name".to_string(),
            identity.job_name.clone().unwrap_or(Value::Null),
        );
        payload.insert(
            "commit_sha".to_string(),
            identity.commit_sha.clone().unwrap_or(Value::Null),
        );
        payload.insert(
            "correlation_id".to_string(),
            identity.correlation_id.clone().unwrap_or(Value::Null),
        );
        payload.insert("occurred_at".to_string(), json!(occurred_at));
        payload.insert("summary".to_string(), json!(summary));
        payload.insert("actor".to_string(), json!(PRODUCER_ACTOR));
        payload.insert("backfilled".to_string(), json!(backfilled));
        payload.insert("reconciled".to_string(), json!(false));
        payload.insert("completion_time_estimated".to_string(), json!(false));
        if let Some(build_number) = build_number {
            payload.insert("build_number".to_string(), build_number.clone());
        }
        if let Some(queue_id) = queue_id {
            payload.insert("queue_id".to_string(), queue_id.clone());
        }
        if let Some(build_result) = build_result {
            payload.insert("build_result".to_string(), json!(build_result));
        }
        if let Some(build_url) = self.build_url(identity, build_number) {
            payload.insert("build_url".to_string(), json!(build_url));
        }
        payload
    }

    /// Persist a pending emission intent, unless already
    /// delivered/pending. The intent holds the COMPLETE payload; a
    /// retry reuses these bytes verbatim.
    pub(in crate::publication::jenkins_lifecycle) fn create_intent(
        &self,
        directory: &Path,
        delivery_id: &str,
        payload: &serde_json::Map<String, Value>,
        progress_record_offset: Option<i64>,
    ) -> bool {
        let mut intents = self.load_state(directory, INTENTS_FILE);
        let emitted = self.load_state(directory, EMITTED_FILE);
        if emitted.contains_key(delivery_id) || intents.contains_key(delivery_id) {
            return false;
        }
        let mut intent = serde_json::Map::new();
        intent.insert("payload".to_string(), Value::Object(payload.clone()));
        intent.insert("created_at".to_string(), json!(iso_from_epoch(self.now())));
        intent.insert("attempt_count".to_string(), json!(0));
        intent.insert("last_attempt_at".to_string(), Value::Null);
        intent.insert(
            "progress_record_offset".to_string(),
            progress_record_offset.map_or(Value::Null, |offset| json!(offset)),
        );
        intents.insert(delivery_id.to_string(), Value::Object(intent));
        self.save_state(directory, INTENTS_FILE, &intents);
        true
    }

    /// Create the submitted record on first sight of a binding.
    pub(in crate::publication::jenkins_lifecycle) fn init_history(
        &self,
        directory: &Path,
        journal: &serde_json::Map<String, Value>,
    ) -> Vec<serde_json::Map<String, Value>> {
        let history = read_history(directory);
        if !history.is_empty() {
            return history;
        }
        let Some(submitted_at) = self.journal_mtime(directory) else {
            return history;
        };
        let mut record = serde_json::Map::new();
        record.insert("state".to_string(), json!("submitted"));
        record.insert(
            "observed_at".to_string(),
            json!(iso_from_epoch(submitted_at)),
        );
        record.insert("source".to_string(), json!("submit"));
        record.insert("payload".to_string(), Value::Null);
        if let Some(queue_id) = journal.get("queue_id") {
            if !queue_id.is_null() {
                record.insert("queue_id".to_string(), queue_id.clone());
            }
        }
        append_history(directory, &record);
        let mut history = history;
        history.push(record);
        history
    }

    /// Append the missing lifecycle transitions up to new_state, in
    /// lifecycle order, creating intents for the payloads.
    pub(in crate::publication::jenkins_lifecycle) fn advance_history(
        &self,
        directory: &Path,
        binding: &Value,
        journal: &serde_json::Map<String, Value>,
        observation: Option<&Value>,
        transition: (&str, &str),
        now: f64,
    ) -> Vec<serde_json::Map<String, Value>> {
        let (new_state, source) = transition;
        let mut history = read_history(directory);
        if history.is_empty() {
            history = self.init_history(directory, journal);
        }
        if history.is_empty() {
            return history;
        }
        let last = history
            .last()
            .and_then(|record| record.get("state"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let last_index = LIFECYCLE_ORDER
            .iter()
            .position(|state| *state == last)
            .unwrap_or(0);
        let target_index = LIFECYCLE_ORDER
            .iter()
            .position(|state| *state == new_state)
            .unwrap_or(0);
        if target_index <= last_index {
            return history;
        }
        let Some(identity) = self.identity(binding, journal) else {
            return history;
        };
        let receipt = observation
            .and_then(Value::as_object)
            .and_then(|object| object.get("receipt"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let submitted_at = history[0]
            .get("observed_at")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let pick = |key: &str| -> Option<Value> {
            match journal.get(key) {
                Some(value) if !value.is_null() => Some(value.clone()),
                _ => receipt.get(key).cloned().filter(|value| !value.is_null()),
            }
        };
        let build_number = pick("build_number");
        let queue_id = pick("queue_id");
        let build_result = if new_state == "finished" {
            map_build_result(receipt.get("jenkins_result"))
        } else {
            None
        };
        let mut any_backfilled = false;
        for state in &LIFECYCLE_ORDER[last_index + 1..=target_index] {
            let state = *state;
            let (record, payload) = if state == "queued" {
                let kind = "build_queued";
                let payload = queue_id.as_ref().map(|queue| {
                    self.lifecycle_payload(
                        &identity,
                        kind,
                        &submitted_at,
                        (None, Some(queue), None),
                        false,
                    )
                });
                let mut record = serde_json::Map::new();
                record.insert("state".to_string(), json!(state));
                record.insert(
                    "queue_id".to_string(),
                    queue_id.clone().unwrap_or(Value::Null),
                );
                record.insert("observed_at".to_string(), json!(submitted_at));
                record.insert("source".to_string(), json!(source));
                record.insert(
                    "payload".to_string(),
                    payload.clone().map_or(Value::Null, Value::Object),
                );
                (record, payload)
            } else if state == "building" {
                let kind = "build_started";
                let occurred_at = iso_from_epoch(now);
                let backfilled = new_state != "building";
                if backfilled {
                    any_backfilled = true;
                }
                let payload = build_number.as_ref().map(|number| {
                    self.lifecycle_payload(
                        &identity,
                        kind,
                        &occurred_at,
                        (Some(number), queue_id.as_ref(), None),
                        backfilled,
                    )
                });
                let mut record = serde_json::Map::new();
                record.insert("state".to_string(), json!(state));
                record.insert(
                    "build_number".to_string(),
                    build_number.clone().unwrap_or(Value::Null),
                );
                record.insert(
                    "queue_id".to_string(),
                    queue_id.clone().unwrap_or(Value::Null),
                );
                record.insert("observed_at".to_string(), json!(occurred_at));
                record.insert("source".to_string(), json!(source));
                record.insert(
                    "payload".to_string(),
                    payload.clone().map_or(Value::Null, Value::Object),
                );
                (record, payload)
            } else {
                let kind = "build_completed";
                let occurred_at = iso_from_epoch(now);
                let payload = match (build_number.as_ref(), build_result) {
                    (Some(number), Some(result)) => Some(self.lifecycle_payload(
                        &identity,
                        kind,
                        &occurred_at,
                        (Some(number), queue_id.as_ref(), Some(result)),
                        any_backfilled,
                    )),
                    _ => None,
                };
                let mut record = serde_json::Map::new();
                record.insert("state".to_string(), json!(state));
                record.insert(
                    "build_number".to_string(),
                    build_number.clone().unwrap_or(Value::Null),
                );
                record.insert(
                    "queue_id".to_string(),
                    queue_id.clone().unwrap_or(Value::Null),
                );
                record.insert("observed_at".to_string(), json!(occurred_at));
                record.insert("source".to_string(), json!(source));
                record.insert(
                    "payload".to_string(),
                    payload.clone().map_or(Value::Null, Value::Object),
                );
                (record, payload)
            };
            append_history(directory, &record);
            history.push(record);
            let Some(payload) = payload else {
                continue;
            };
            let action_id = binding
                .get("request")
                .and_then(|request| request.get("action_id"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let kind = payload
                .get("event_kind")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let delivery_id = producer_lifecycle_delivery_id(action_id, kind);
            self.create_intent(directory, &delivery_id, &payload, None);
        }
        history
    }
}
