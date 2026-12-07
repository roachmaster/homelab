use std::path::PathBuf;

use serde_json::{json, Value};

use crate::durable_files::durable_json;

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use forge_ci_common::config::JenkinsConfig;
use forge_ci_common::events::{validate_build_url, validate_origin};
use forge_ci_common::store::JenkinsStorePort;

use crate::trusted_delivery::DeliveryConfig;

pub const PRODUCER_ACTOR: &str = "service:forge-publication-worker";
pub const STAGE_STARTED: &str = "stage_started";
pub const STAGE_COMPLETED: &str = "stage_completed";
pub const BACKOFF_BASE_SECONDS: i64 = 5;
pub const BACKOFF_MULTIPLIER: i64 = 3;
pub const BACKOFF_CAP_SECONDS: i64 = 300;
pub const MAX_INTENT_AGE_SECONDS: f64 = 24.0 * 3600.0;
pub const PROGRESS_MAX_BYTES: u64 = 1024 * 1024;
pub const LIFECYCLE_ORDER: [&str; 4] = ["submitted", "queued", "building", "finished"];
pub const HISTORY_FILE: &str = "lifecycle.jsonl";
pub const EMITTED_FILE: &str = "emitted.json";
pub const INTENTS_FILE: &str = "pending-emissions.json";
pub const RECONCILIATION_FILE: &str = "reconciliation.json";
pub const PROGRESS_STATE_FILE: &str = "progress-state.json";

/// Map a Jenkins result word to a DTO build_result value, or None.
pub fn map_build_result(value: Option<&Value>) -> Option<&'static str> {
    let raw = value?.as_str()?.trim().to_ascii_uppercase();
    match raw.as_str() {
        "SUCCESS" => Some("success"),
        "FAILURE" => Some("failure"),
        "UNSTABLE" => Some("unstable"),
        "ABORTED" => Some("aborted"),
        "NOT_BUILT" => Some("not_built"),
        _ => None,
    }
}

/// Map a verifier returncode to a DTO stage_status value: 0 success,
/// 124 timeout abort, anything else failure.
pub fn map_stage_status(returncode: i64) -> &'static str {
    match returncode {
        0 => "success",
        124 => "aborted",
        _ => "failure",
    }
}

/// Producer delivery id: `<action_id>:<kind>` (plain form; the tracker
/// path above uses the digest form).
pub fn producer_lifecycle_delivery_id(action_id: &str, kind: &str) -> String {
    format!("{action_id}:{kind}")
}

/// Producer stage delivery id: `<action_id>:<kind>:<index>`.
pub fn producer_stage_delivery_id(action_id: &str, kind: &str, index: i64) -> String {
    format!("{action_id}:{kind}:{index}")
}

// -- ISO-8601 UTC helpers (the producer's _iso/_parse_iso) -------------------

pub(super) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub(super) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Format epoch seconds as the UTC ISO-8601 string the DTO validates
/// (_iso): fractional seconds (6 digits) only when nonzero.
pub fn iso_from_epoch(epoch_seconds: f64) -> String {
    let mut secs = epoch_seconds.floor() as i64;
    let mut micros = ((epoch_seconds - secs as f64) * 1_000_000.0).round() as i64;
    if micros >= 1_000_000 {
        secs += 1;
        micros -= 1_000_000;
    }
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    if micros != 0 {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{micros:06}Z")
    } else {
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
    }
}

/// Parse an ISO-8601 UTC timestamp produced by iso_from_epoch (or
/// None) back to epoch seconds (_parse_iso).
pub fn parse_iso_epoch(value: Option<&Value>) -> Option<f64> {
    let text = value?.as_str()?;
    let (date, time) = text.split_once('T')?;
    let time = time.strip_suffix('Z')?;
    let mut date_parts = date.split('-');
    let year: i64 = date_parts.next()?.parse().ok()?;
    let month: u32 = date_parts.next()?.parse().ok()?;
    let day: u32 = date_parts.next()?.parse().ok()?;
    if date_parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (hms, micros) = match time.split_once('.') {
        Some((hms, fraction)) => {
            if fraction.is_empty()
                || fraction.len() > 6
                || !fraction.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let scaled = format!("{fraction:0<6}");
            (hms, scaled.parse::<i64>().ok()?)
        }
        None => (time, 0),
    };
    let mut time_parts = hms.split(':');
    let hour: i64 = time_parts.next()?.parse().ok()?;
    let minute: i64 = time_parts.next()?.parse().ok()?;
    let second: i64 = time_parts.next()?.parse().ok()?;
    if time_parts.next().is_some() || hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some((days * 86_400 + hour * 3600 + minute * 60 + second) as f64 + micros as f64 / 1_000_000.0)
}

// -- small state-file helpers -------------------------------------------------

/// Read a small JSON object file from the worker's own state
/// directory, with the symlink/size guards of _read_json_file.
pub(super) fn read_json_file(path: &Path) -> Option<serde_json::Map<String, Value>> {
    if std::fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut raw = Vec::new();
    Read::take(&mut file, 1024 * 1024 + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() > 1024 * 1024 {
        return None;
    }
    let value: Value = serde_json::from_slice(&raw).ok()?;
    value.as_object().cloned()
}

pub(super) fn read_history(directory: &Path) -> Vec<serde_json::Map<String, Value>> {
    let path = directory.join(HISTORY_FILE);
    let mut records = Vec::new();
    if std::fs::symlink_metadata(&path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return records;
    }
    let Ok(raw) = std::fs::read(&path) else {
        return records;
    };
    if raw.len() > 1024 * 1024 {
        return Vec::new();
    }
    for line in raw.split(|byte| *byte == b'\n') {
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if let Some(object) = record.as_object() {
            if object
                .get("state")
                .and_then(Value::as_str)
                .is_some_and(|state| LIFECYCLE_ORDER.contains(&state))
            {
                records.push(object.clone());
            }
        }
    }
    records
}

pub(super) fn append_history(directory: &Path, record: &serde_json::Map<String, Value>) {
    let path = directory.join(HISTORY_FILE);
    let line = format!("{}\n", Value::Object(record.clone()));
    let mut options = std::fs::OpenOptions::new();
    options
        .write(true)
        .create(true)
        .append(true)
        .custom_flags(crate::durable_files::O_NOFOLLOW)
        .mode(0o600);
    if let Ok(mut file) = options.open(path) {
        let _ = file.write_all(line.as_bytes());
        let _ = file.sync_all();
    }
}

/// Return the endpoint (origin) from the Rust CLI's Jenkins config
/// file; credentials in the same file are never parsed or retained.
pub(super) fn read_jenkins_cli_endpoint(config_path: &Path) -> Option<String> {
    if std::fs::symlink_metadata(config_path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return None;
    }
    let raw = std::fs::read(config_path).ok()?;
    if raw.len() > 64 * 1024 {
        return None;
    }
    let value: Value = serde_json::from_slice(&raw).ok()?;
    value.get("endpoint")?.as_str().map(str::to_string)
}

/// Jenkins build URL for a job: <origin>/job/<segments>/<number>/,
/// or None when the result does not validate against the origin.
pub(super) fn build_url_for(origin: &str, job_name: &str, build_number: &Value) -> Option<String> {
    let url = format!(
        "{}/job/{}/{}/",
        origin,
        job_name.replace('/', "/job/"),
        display_value(build_number)
    );
    validate_build_url(&url, Some(origin)).ok()
}

/// Python f-string rendering of a JSON scalar for summaries and URLs.
pub(super) fn display_value(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => if *flag { "True" } else { "False" }.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

// -- the producer ---------------------------------------------------------------

pub(super) type ProgressRecords = Vec<(i64, serde_json::Map<String, Value>)>;

pub(super) struct ProducerIdentity {
    pub(super) project_alias: Option<Value>,
    pub(super) jenkins_instance: String,
    pub(super) job_name: Option<Value>,
    pub(super) commit_sha: Option<Value>,
    pub(super) correlation_id: Option<Value>,
    pub(super) origin: Option<String>,
}

pub(super) type ProducerClock = Box<dyn Fn() -> f64 + Send + Sync>;

pub struct LifecycleProducer {
    pub(super) store: Box<dyn JenkinsStorePort>,
    pub(super) config: DeliveryConfig,
    pub(super) jenkins_config: Option<JenkinsConfig>,
    pub(super) clock: ProducerClock,
    pub(super) progress_owner: u32,
}

/// Build the lifecycle producer for a delivery config, or None when
/// the config names no Jenkins instance (create_lifecycle_producer).
/// The store replaces Python's connect_factory-built JenkinsStore:
/// composition hands over a ready store port.
pub fn create_lifecycle_producer(
    delivery_config: &DeliveryConfig,
    jenkins_config: Option<&JenkinsConfig>,
    store: Option<Box<dyn JenkinsStorePort>>,
    clock: Option<ProducerClock>,
) -> Result<Option<LifecycleProducer>, String> {
    let Some(instance) = delivery_config.jenkins_instance.clone() else {
        return Ok(None);
    };
    let Some(jenkins_config) = jenkins_config else {
        return Err("lifecycle producer requires a Jenkins event configuration".to_string());
    };
    let origin = jenkins_config.instance_origin(&instance).ok_or_else(|| {
        format!("lifecycle producer Jenkins instance is not admitted: {instance}")
    })?;
    let endpoint = delivery_config
        .ci_service
        .as_ref()
        .map(|svc| svc.endpoint.clone())
        .or_else(|| read_jenkins_cli_endpoint(&delivery_config.jenkins_config));
    let endpoint_ok = endpoint
        .as_deref()
        .and_then(|value| validate_origin(value).ok())
        .is_some_and(|normalized| normalized == origin);
    if !endpoint_ok {
        return Err(
            "lifecycle producer Jenkins origin does not match the delivery client".to_string(),
        );
    }
    let Some(store) = store else {
        return Err("lifecycle producer requires a database connect factory".to_string());
    };
    Ok(Some(LifecycleProducer::new(
        store,
        delivery_config.clone(),
        Some(jenkins_config.clone()),
        clock,
        0,
    )))
}

impl LifecycleProducer {
    pub fn new(
        store: Box<dyn JenkinsStorePort>,
        delivery_config: DeliveryConfig,
        jenkins_config: Option<JenkinsConfig>,
        clock: Option<ProducerClock>,
        progress_owner: u32,
    ) -> Self {
        Self {
            store,
            config: delivery_config,
            jenkins_config,
            clock: clock.unwrap_or_else(|| {
                Box::new(|| {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_secs_f64())
                        .unwrap_or(0.0)
                })
            }),
            progress_owner,
        }
    }

    pub(super) fn now(&self) -> f64 {
        (self.clock)()
    }

    // -- identity ---------------------------------------------------------

    /// Resolve the event identity from the binding and the journal.
    /// The journaled instance wins over the delivery config. Returns
    /// None when no Jenkins instance can be established (fail closed).
    pub(super) fn identity(
        &self,
        binding: &Value,
        journal: &serde_json::Map<String, Value>,
    ) -> Option<ProducerIdentity> {
        let request = binding
            .get("request")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let journal_instance = journal.get("jenkins_instance").and_then(Value::as_str);
        let config_instance = self.config.jenkins_instance.as_deref();
        let instance = journal_instance.or(config_instance)?.to_string();
        if let Some(config) = &self.jenkins_config {
            config.instance_origin(&instance)?;
        }
        let origin = self
            .jenkins_config
            .as_ref()
            .and_then(|config| config.instance_origin(&instance).map(str::to_string));
        Some(ProducerIdentity {
            project_alias: request.get("project_alias").cloned(),
            jenkins_instance: instance,
            job_name: Some(Value::String(self.config.jenkins_job.clone())),
            commit_sha: request.get("candidate_commit").cloned(),
            correlation_id: request.get("action_id").cloned(),
            origin,
        })
    }

    pub(super) fn build_url(
        &self,
        identity: &ProducerIdentity,
        build_number: Option<&Value>,
    ) -> Option<String> {
        let origin = identity.origin.as_ref()?;
        let build_number = build_number?;
        let job_name = identity.job_name.as_ref()?.as_str()?;
        build_url_for(origin, job_name, build_number)
    }

    // -- per-binding state files ------------------------------------------

    pub(super) fn directory(&self, action_id: &str) -> PathBuf {
        self.config.state_root.join("actions").join(action_id)
    }

    pub(super) fn load_state(
        &self,
        directory: &Path,
        filename: &str,
    ) -> serde_json::Map<String, Value> {
        read_json_file(&directory.join(filename)).unwrap_or_default()
    }

    pub(super) fn save_state(
        &self,
        directory: &Path,
        filename: &str,
        value: &serde_json::Map<String, Value>,
    ) {
        let _ = durable_json(
            &directory.join(filename),
            &Value::Object(value.clone()),
            0o600,
        );
    }

    pub(super) fn read_journal(&self, directory: &Path) -> serde_json::Map<String, Value> {
        read_json_file(&directory.join("jenkins.json")).unwrap_or_default()
    }

    pub(super) fn journal_mtime(&self, directory: &Path) -> Option<f64> {
        let metadata = std::fs::metadata(directory.join("jenkins.json")).ok()?;
        let modified = metadata.modified().ok()?;
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_secs_f64())
    }

    pub(super) fn read_observation(&self, directory: &Path) -> Option<Value> {
        read_json_file(&directory.join("observation.json")).map(Value::Object)
    }

    pub(super) fn read_binding(&self, directory: &Path, action_id: &str) -> Option<Value> {
        let binding = read_json_file(&directory.join("native-binding.json"))?;
        let request = binding.get("request")?.as_object()?;
        if request.get("action_id").and_then(Value::as_str) != Some(action_id) {
            return None;
        }
        Some(Value::Object(binding))
    }

    // -- observation handling ----------------------------------------------

    /// Check a live observation against the journaled binding: a
    /// journaled build_number or queue_id that disagrees excludes the
    /// observation; a missing value on either side is not a mismatch.
    pub(super) fn observation_matches_journal(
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
    pub(super) fn lifecycle_state(&self, observation: Option<&Value>) -> Option<&'static str> {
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
    pub(super) fn lifecycle_payload(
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
    pub(super) fn create_intent(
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
    pub(super) fn init_history(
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
    pub(super) fn advance_history(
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
