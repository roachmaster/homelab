use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};

use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use super::producer_history::*;

// -- progress state -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub(super) struct ProgressState {
    pub(super) offset: i64,
    pub(super) dev: Option<i64>,
    pub(super) ino: Option<i64>,
    pub(super) starts: serde_json::Map<String, Value>,
    pub(super) completions: serde_json::Map<String, Value>,
}

impl Default for ProgressState {
    fn default() -> Self {
        Self {
            offset: 0,
            dev: None,
            ino: None,
            starts: serde_json::Map::new(),
            completions: serde_json::Map::new(),
        }
    }
}

impl ProgressState {
    pub(super) fn from_value(value: &serde_json::Map<String, Value>) -> Self {
        Self {
            offset: value.get("offset").and_then(Value::as_i64).unwrap_or(0),
            dev: value.get("dev").and_then(Value::as_i64),
            ino: value.get("ino").and_then(Value::as_i64),
            starts: value
                .get("starts")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            completions: value
                .get("completions")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
        }
    }

    pub(super) fn to_value(&self) -> serde_json::Map<String, Value> {
        let mut value = serde_json::Map::new();
        value.insert("offset".to_string(), json!(self.offset));
        value.insert(
            "dev".to_string(),
            self.dev.map_or(Value::Null, |dev| json!(dev)),
        );
        value.insert(
            "ino".to_string(),
            self.ino.map_or(Value::Null, |ino| json!(ino)),
        );
        value.insert("starts".to_string(), Value::Object(self.starts.clone()));
        value.insert(
            "completions".to_string(),
            Value::Object(self.completions.clone()),
        );
        value
    }
}

impl LifecycleProducer {
    pub(super) fn progress_path(&self, action_id: &str) -> PathBuf {
        self.config
            .results_root
            .join(format!("{action_id}.progress.jsonl"))
    }

    /// Tail the verifier's progress file from the persisted offset.
    /// Returns (records, new_state): validated (byte_offset, record)
    /// pairs in file order and the updated progress state. The header
    /// must bind the file to this action and gate manifest, or the
    /// whole file is ignored. A replaced file restarts the tail at 0;
    /// a record is consumed only when its line ends with a newline.
    pub(super) fn read_progress_records(
        &self,
        binding: &Value,
        state: &ProgressState,
    ) -> (ProgressRecords, ProgressState) {
        let action_id = binding
            .get("request")
            .and_then(|request| request.get("action_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let path = self.progress_path(&action_id);
        let mut new_state = state.clone();
        let mut options = std::fs::OpenOptions::new();
        options
            .read(true)
            .custom_flags(crate::publication::durable_files::O_NOFOLLOW);
        let Ok(mut file) = options.open(&path) else {
            return (Vec::new(), new_state);
        };
        let Ok(info) = file.metadata() else {
            return (Vec::new(), new_state);
        };
        if !info.is_file()
            || info.nlink() != 1
            || info.uid() != self.progress_owner
            || info.mode() & 0o022 != 0
        {
            return (Vec::new(), new_state);
        }
        if info.len() > PROGRESS_MAX_BYTES {
            return (Vec::new(), new_state);
        }
        if (new_state.dev, new_state.ino) != (Some(info.dev() as i64), Some(info.ino() as i64)) {
            new_state.offset = 0;
            new_state.dev = Some(info.dev() as i64);
            new_state.ino = Some(info.ino() as i64);
        }
        let mut offset = new_state.offset;
        if offset > info.len() as i64 {
            offset = 0;
            new_state.offset = 0;
        }
        if file.seek(SeekFrom::Start(offset as u64)).is_err() {
            return (Vec::new(), new_state);
        }
        let mut raw = Vec::new();
        if file.read_to_end(&mut raw).is_err() {
            return (Vec::new(), new_state);
        }
        let raw = &raw[..(info.len() as i64 - offset).min(raw.len() as i64) as usize];
        let Some(manifest) = binding["request"]
            .get("gate_manifest_sha256")
            .or_else(|| binding.get("native_gate_manifest_sha256"))
            .and_then(Value::as_str)
        else {
            return (Vec::new(), new_state);
        };
        let mut records = Vec::new();
        let mut consumed: i64 = 0;
        let mut lines = raw.split_inclusive(|byte| *byte == b'\n');
        if offset == 0 {
            let Some(header) = lines.next().filter(|line| line.ends_with(b"\n")) else {
                return (records, new_state);
            };
            let Ok(header_value) = serde_json::from_slice::<Value>(header) else {
                return (records, new_state);
            };
            if !header_value.is_object()
                || header_value.get("kind").is_some()
                || header_value["action_id"].as_str() != Some(action_id.as_str())
                || header_value["gate_manifest_sha256"].as_str() != Some(manifest)
            {
                return (records, new_state);
            }
            consumed = header.len() as i64;
        }
        for line in lines {
            if !line.ends_with(b"\n") {
                // The verifier may still be writing this record.
                break;
            }
            let record_offset = offset + consumed;
            consumed += line.len() as i64;
            let Ok(record) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            let Some(record) = record.as_object() else {
                continue;
            };
            if record.get("action_id").is_some_and(|action| {
                !action.is_null() && action.as_str() != Some(action_id.as_str())
            }) || record
                .get("gate_manifest_sha256")
                .is_some_and(|gate| gate.as_str() != Some(manifest))
            {
                continue;
            }
            let kind = record.get("kind").and_then(Value::as_str);
            if kind != Some(STAGE_STARTED) && kind != Some(STAGE_COMPLETED) {
                continue;
            }
            if !record
                .get("index")
                .and_then(Value::as_i64)
                .is_some_and(|index| index >= 0)
            {
                continue;
            }
            records.push((record_offset, record.clone()));
        }
        new_state.offset = offset + consumed;
        (records, new_state)
    }

    /// Consume new progress records; persist starts/completions. A
    /// stage start is persist-before-acknowledge: its intent is
    /// created before the offset advances past the record. A stage
    /// completion is NOT emitted live; it is recorded for terminal
    /// reconciliation.
    pub(super) fn tail_progress(
        &self,
        directory: &Path,
        binding: &Value,
        journal: &serde_json::Map<String, Value>,
        now: f64,
    ) {
        let state = ProgressState::from_value(&self.load_state(directory, PROGRESS_STATE_FILE));
        let (records, mut new_state) = self.read_progress_records(binding, &state);
        if records.is_empty() && new_state == state {
            return;
        }
        let Some(identity) = self.identity(binding, journal) else {
            return;
        };
        let action_id = binding
            .get("request")
            .and_then(|request| request.get("action_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        for (record_offset, record) in &records {
            let index = record.get("index").and_then(Value::as_i64).unwrap_or(0);
            let kind = record
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if kind == STAGE_STARTED {
                let key = index.to_string();
                let delivery_id = producer_stage_delivery_id(&action_id, STAGE_STARTED, index);
                let emitted = self.load_state(directory, EMITTED_FILE);
                let intents = self.load_state(directory, INTENTS_FILE);
                if !new_state.starts.contains_key(&key) {
                    // Prefer the existing intent's occurred_at: after a
                    // crash between the intent write and the progress
                    // save, the re-read start keeps the first-sight time.
                    let existing_at = intents
                        .get(&delivery_id)
                        .and_then(|intent| intent.get("payload"))
                        .and_then(|payload| payload.get("occurred_at"))
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    new_state.starts.insert(
                        key.clone(),
                        json!(existing_at.unwrap_or_else(|| iso_from_epoch(now))),
                    );
                }
                let occurred_at = new_state
                    .starts
                    .get(&key)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                if !emitted.contains_key(&delivery_id) && !intents.contains_key(&delivery_id) {
                    let Some(build_number) = journal.get("build_number").filter(|v| !v.is_null())
                    else {
                        // Keep this record pending until the durable intent can
                        // include the observed build number.
                        new_state.offset = *record_offset;
                        break;
                    };
                    let payload = self.stage_payload(
                        &identity,
                        STAGE_STARTED,
                        index,
                        &occurred_at,
                        None,
                        Some(build_number),
                        journal.get("queue_id").filter(|v| !v.is_null()),
                        false,
                        false,
                        false,
                        None,
                    );
                    self.create_intent(directory, &delivery_id, &payload, Some(*record_offset));
                }
            } else if kind == STAGE_COMPLETED {
                let key = index.to_string();
                if !new_state.completions.contains_key(&key) {
                    let mut completion = serde_json::Map::new();
                    completion.insert(
                        "rc".to_string(),
                        record.get("rc").cloned().unwrap_or(Value::Null),
                    );
                    completion.insert(
                        "elapsed_ms".to_string(),
                        record.get("elapsed_ms").cloned().unwrap_or(Value::Null),
                    );
                    completion.insert(
                        "monotonic_ms".to_string(),
                        record.get("monotonic_ms").cloned().unwrap_or(Value::Null),
                    );
                    completion.insert("observed_at".to_string(), json!(iso_from_epoch(now)));
                    new_state.completions.insert(key, Value::Object(completion));
                }
            }
        }
        self.save_state(directory, PROGRESS_STATE_FILE, &new_state.to_value());
    }

    /// Build the complete event payload for one stage event.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stage_payload(
        &self,
        identity: &ProducerIdentity,
        kind: &str,
        index: i64,
        occurred_at: &str,
        stage_status: Option<&str>,
        build_number: Option<&Value>,
        queue_id: Option<&Value>,
        backfilled: bool,
        reconciled: bool,
        completion_time_estimated: bool,
        started_at: Option<&str>,
    ) -> serde_json::Map<String, Value> {
        let summary = if kind == STAGE_STARTED {
            format!("Check {index} started")
        } else {
            format!(
                "Check {index} completed: {}",
                stage_status.unwrap_or("None")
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
            json!(producer_stage_delivery_id(&correlation, kind, index)),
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
        payload.insert("stage_name".to_string(), json!(format!("check_{index}")));
        payload.insert("backfilled".to_string(), json!(backfilled));
        payload.insert("reconciled".to_string(), json!(reconciled));
        payload.insert(
            "completion_time_estimated".to_string(),
            json!(completion_time_estimated),
        );
        if let Some(stage_status) = stage_status {
            payload.insert("stage_status".to_string(), json!(stage_status));
        }
        if let Some(build_number) = build_number {
            payload.insert("build_number".to_string(), build_number.clone());
        }
        if let Some(queue_id) = queue_id {
            payload.insert("queue_id".to_string(), queue_id.clone());
        }
        if let Some(started_at) = started_at {
            payload.insert("started_at".to_string(), json!(started_at));
        }
        if let Some(build_url) = self.build_url(identity, build_number) {
            payload.insert("build_url".to_string(), json!(build_url));
        }
        payload
    }

    /// Map the receipt's stages list to {index: status} for check_N
    /// entries.
    pub(super) fn receipt_stages(
        &self,
        receipt: &serde_json::Map<String, Value>,
    ) -> BTreeMap<i64, String> {
        let mut stages = BTreeMap::new();
        let Some(raw) = receipt.get("stages").and_then(Value::as_array) else {
            return stages;
        };
        for entry in raw {
            let Some(entry) = entry.as_object() else {
                continue;
            };
            let Some(name) = entry.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(suffix) = name.strip_prefix("check_") else {
                continue;
            };
            let Ok(index) = suffix.parse::<i64>() else {
                continue;
            };
            if let Some(rc) = entry.get("returncode").and_then(Value::as_i64) {
                stages.insert(index, map_stage_status(rc).to_string());
            } else if entry.get("status").and_then(Value::as_str) == Some("passed") {
                stages.insert(index, "success".to_string());
            } else if entry.get("status").and_then(Value::as_str) == Some("failed") {
                stages.insert(index, "failure".to_string());
            }
        }
        stages
    }

    /// Decide every stage's completion from progress vs receipt. The
    /// decisions persist to reconciliation.json BEFORE any
    /// stage_completed intent is created; the receipt wins every
    /// disagreement; only a conflict permanently excludes a stage.
    pub(super) fn terminal_reconcile(
        &self,
        directory: &Path,
        binding: &Value,
        journal: &serde_json::Map<String, Value>,
        observation: Option<&Value>,
        now: f64,
    ) {
        if !self.load_state(directory, RECONCILIATION_FILE).is_empty() {
            return;
        }
        let receipt = observation
            .and_then(Value::as_object)
            .and_then(|object| object.get("receipt"))
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let receipt_stages = self.receipt_stages(&receipt);
        let progress = ProgressState::from_value(&self.load_state(directory, PROGRESS_STATE_FILE));
        let Some(identity) = self.identity(binding, journal) else {
            return;
        };
        let pick = |key: &str| -> Option<Value> {
            match journal.get(key) {
                Some(value) if !value.is_null() => Some(value.clone()),
                _ => receipt.get(key).cloned().filter(|value| !value.is_null()),
            }
        };
        let build_number = pick("build_number");
        let queue_id = pick("queue_id");
        let mut indices: Vec<i64> = receipt_stages.keys().cloned().collect();
        for key in progress.completions.keys().chain(progress.starts.keys()) {
            if let Ok(index) = key.parse::<i64>() {
                if !indices.contains(&index) {
                    indices.push(index);
                }
            }
        }
        indices.sort();
        let mut decisions = serde_json::Map::new();
        for index in indices {
            let key = index.to_string();
            let receipt_status = receipt_stages.get(&index);
            let completion = progress.completions.get(&key).and_then(Value::as_object);
            let progress_status = completion
                .and_then(|entry| entry.get("rc"))
                .and_then(Value::as_i64)
                .map(map_stage_status);
            let start_at = progress.starts.get(&key).and_then(Value::as_str);
            let (outcome, reason, payload);
            if let (Some(receipt_status), Some(progress_status)) = (receipt_status, progress_status)
            {
                if receipt_status == progress_status {
                    outcome = "eligible";
                    reason = "progress and receipt agree".to_string();
                    payload = Some(
                        self.stage_payload(
                            &identity,
                            STAGE_COMPLETED,
                            index,
                            completion
                                .and_then(|entry| entry.get("observed_at"))
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                            Some(receipt_status),
                            build_number.as_ref(),
                            queue_id.as_ref(),
                            false,
                            false,
                            false,
                            None,
                        ),
                    );
                } else {
                    outcome = "suppressed_conflict";
                    reason = format!(
                        "progress rc status {progress_status} disagrees with receipt status {receipt_status}; receipt wins, no event"
                    );
                    payload = None;
                }
            } else if receipt_status.is_some() && progress_status.is_none() && completion.is_none()
            {
                if start_at.is_some() {
                    outcome = "eligible";
                    reason = "start observed, no progress completion; receipt decides, completion time estimated".to_string();
                    payload = Some(self.stage_payload(
                        &identity,
                        STAGE_COMPLETED,
                        index,
                        &iso_from_epoch(now),
                        receipt_status.map(String::as_str),
                        build_number.as_ref(),
                        queue_id.as_ref(),
                        true,
                        true,
                        true,
                        start_at,
                    ));
                } else {
                    outcome = "eligible";
                    reason = "receipt entry with no progress record; reconciled at terminal time"
                        .to_string();
                    payload = Some(self.stage_payload(
                        &identity,
                        STAGE_COMPLETED,
                        index,
                        &iso_from_epoch(now),
                        receipt_status.map(String::as_str),
                        build_number.as_ref(),
                        queue_id.as_ref(),
                        true,
                        true,
                        false,
                        None,
                    ));
                }
            } else if receipt_status.is_some() && progress_status.is_none() && completion.is_some()
            {
                outcome = "eligible";
                reason = "progress completion without a mappable rc; receipt decides".to_string();
                payload = Some(self.stage_payload(
                    &identity,
                    STAGE_COMPLETED,
                    index,
                    &iso_from_epoch(now),
                    receipt_status.map(String::as_str),
                    build_number.as_ref(),
                    queue_id.as_ref(),
                    true,
                    true,
                    false,
                    None,
                ));
            } else if receipt_status.is_none() && progress_status.is_some() {
                outcome = "suppressed_conflict";
                reason =
                    "progress completion with no receipt entry; receipt wins, no event".to_string();
                payload = None;
            } else {
                // A start with no receipt entry gets no decision yet.
                continue;
            }
            let mut decision = serde_json::Map::new();
            decision.insert("index".to_string(), json!(index));
            decision.insert("outcome".to_string(), json!(outcome));
            decision.insert(
                "receipt_status".to_string(),
                receipt_status.map_or(Value::Null, |status| json!(status)),
            );
            decision.insert(
                "progress_status".to_string(),
                progress_status.map_or(Value::Null, |status| json!(status)),
            );
            decision.insert("reason".to_string(), json!(reason));
            decision.insert("decided_at".to_string(), json!(iso_from_epoch(now)));
            decision.insert(
                "payload".to_string(),
                payload.map_or(Value::Null, Value::Object),
            );
            decisions.insert(key, Value::Object(decision));
        }
        self.save_state(directory, RECONCILIATION_FILE, &decisions);
        let action_id = binding
            .get("request")
            .and_then(|request| request.get("action_id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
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
            let delivery_id = producer_stage_delivery_id(&action_id, STAGE_COMPLETED, index);
            self.create_intent(directory, &delivery_id, payload, None);
        }
    }
}

// -- delivery -------------------------------------------------------------------
