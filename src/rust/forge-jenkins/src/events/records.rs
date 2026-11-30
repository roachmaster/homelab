use super::types::{JenkinsBuildResult, JenkinsEventKind, JenkinsStageStatus};
use super::types::{
    MAX_BRANCH_BYTES, MAX_BUILD_NUMBER, MAX_DURATION_MS, MAX_QUEUE_ID, MAX_STAGE_NAME_BYTES,
    MAX_SUMMARY_BYTES,
};
use super::validate::{
    is_branch_scope, is_uuid36, parse_utc_timestamp, sha256_canonical, validate_actor,
    validate_bounded_text, validate_build_url, validate_commit_sha, validate_correlation_id,
    validate_delivery_id, validate_identifier, validate_int_range, validate_job_name,
    validate_sha256,
};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct JenkinsEventEmitParams {
    pub project_alias: String,
    pub jenkins_instance: String,
    pub job_name: String,
    pub delivery_id: String,
    pub event_kind: String,
    pub occurred_at: String,
    pub summary: String,
    pub build_number: Option<i64>,
    pub queue_id: Option<i64>,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    pub build_result: Option<String>,
    pub stage_name: Option<String>,
    pub stage_status: Option<String>,
    pub duration_ms: Option<i64>,
    pub build_url: Option<String>,
    pub correlation_id: Option<String>,
    pub actor: Option<String>,
    pub backfilled: bool,
    pub reconciled: bool,
    pub completion_time_estimated: bool,
    pub started_at: Option<String>,
    pub action_id: Option<String>,
    pub branch_scope: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JenkinsEventEmit {
    pub project_alias: String,
    pub jenkins_instance: String,
    pub job_name: String,
    pub delivery_id: String,
    pub event_kind: JenkinsEventKind,
    pub occurred_at: String,
    pub summary: String,
    pub build_number: Option<i64>,
    pub queue_id: Option<i64>,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    pub build_result: Option<JenkinsBuildResult>,
    pub stage_name: Option<String>,
    pub stage_status: Option<JenkinsStageStatus>,
    pub duration_ms: Option<i64>,
    pub build_url: Option<String>,
    pub correlation_id: Option<String>,
    pub actor: Option<String>,
    pub backfilled: bool,
    pub reconciled: bool,
    pub completion_time_estimated: bool,
    pub started_at: Option<String>,
    pub action_id: Option<String>,
    pub branch_scope: Option<String>,
}

impl JenkinsEventEmit {
    /// Validating construction (the Python dataclass
    /// __post_init__): every field rule runs here.
    pub fn create(params: JenkinsEventEmitParams) -> Result<Self, String> {
        validate_identifier(&params.project_alias, "project_alias")?;
        validate_identifier(&params.jenkins_instance, "jenkins_instance")?;
        validate_job_name(&params.job_name)?;
        validate_delivery_id(&params.delivery_id)?;
        let kind = JenkinsEventKind::parse(&params.event_kind)?;
        let occurred_at = parse_utc_timestamp(&params.occurred_at)?;
        validate_bounded_text(&params.summary, MAX_SUMMARY_BYTES, "summary")?;
        if let Some(build_number) = params.build_number {
            validate_int_range(build_number, 1, MAX_BUILD_NUMBER, "build_number")?;
        }
        if let Some(queue_id) = params.queue_id {
            validate_int_range(queue_id, 1, MAX_QUEUE_ID, "queue_id")?;
        }
        if let Some(commit_sha) = &params.commit_sha {
            validate_commit_sha(commit_sha)?;
        }
        if let Some(branch) = &params.branch {
            validate_bounded_text(branch, MAX_BRANCH_BYTES, "branch")?;
        }
        let build_result = params
            .build_result
            .as_deref()
            .map(JenkinsBuildResult::parse)
            .transpose()?;
        if let Some(stage_name) = &params.stage_name {
            validate_bounded_text(stage_name, MAX_STAGE_NAME_BYTES, "stage_name")?;
        }
        let stage_status = params
            .stage_status
            .as_deref()
            .map(JenkinsStageStatus::parse)
            .transpose()?;
        if let Some(duration_ms) = params.duration_ms {
            validate_int_range(duration_ms, 0, MAX_DURATION_MS, "duration_ms")?;
        }
        if let Some(build_url) = &params.build_url {
            validate_build_url(build_url, None)?;
        }
        if let Some(correlation_id) = &params.correlation_id {
            validate_correlation_id(correlation_id)?;
        }
        if let Some(actor) = &params.actor {
            validate_actor(actor)?;
        }
        if let Some(action_id) = &params.action_id {
            if !is_uuid36(action_id) {
                return Err("Invalid Jenkins action_id".to_string());
            }
        }
        if let Some(branch_scope) = &params.branch_scope {
            if !is_branch_scope(branch_scope) {
                return Err("Invalid Jenkins branch_scope".to_string());
            }
        }
        let started_at = params
            .started_at
            .as_deref()
            .map(parse_utc_timestamp)
            .transpose()?;
        if params.completion_time_estimated && kind != JenkinsEventKind::StageCompleted {
            return Err("completion_time_estimated is allowed only on stage_completed".to_string());
        }
        if started_at.is_some() && !params.completion_time_estimated {
            return Err("started_at requires completion_time_estimated".to_string());
        }
        if let Some(started) = &started_at {
            if started.as_str() > occurred_at.as_str() {
                return Err("started_at must not be after occurred_at".to_string());
            }
        }
        let no_stage = params.stage_name.is_none() && params.stage_status.is_none();
        match kind {
            JenkinsEventKind::BuildQueued => {
                if params.queue_id.is_none()
                    || params.build_number.is_some()
                    || build_result.is_some()
                    || !no_stage
                {
                    return Err("build_queued requires queue_id and forbids build_number/build_result/stage fields".to_string());
                }
            }
            JenkinsEventKind::BuildStarted => {
                if params.build_number.is_none() || build_result.is_some() || !no_stage {
                    return Err(
                        "build_started requires build_number and forbids build_result/stage fields"
                            .to_string(),
                    );
                }
            }
            JenkinsEventKind::BuildCompleted => {
                if params.build_number.is_none() || build_result.is_none() || !no_stage {
                    return Err("build_completed requires build_number and build_result and forbids stage fields".to_string());
                }
            }
            JenkinsEventKind::StageStarted => {
                if params.build_number.is_none()
                    || build_result.is_some()
                    || params.stage_name.is_none()
                    || stage_status.is_some()
                {
                    return Err("stage_started requires build_number and stage_name and forbids build_result/stage_status".to_string());
                }
            }
            JenkinsEventKind::StageCompleted => {
                if params.build_number.is_none()
                    || build_result.is_some()
                    || params.stage_name.is_none()
                    || stage_status.is_none()
                {
                    return Err(
                        "stage_completed requires build_number, stage_name, and stage_status"
                            .to_string(),
                    );
                }
            }
        }
        Ok(JenkinsEventEmit {
            project_alias: params.project_alias,
            jenkins_instance: params.jenkins_instance,
            job_name: params.job_name,
            delivery_id: params.delivery_id,
            event_kind: kind,
            occurred_at,
            summary: params.summary,
            build_number: params.build_number,
            queue_id: params.queue_id,
            commit_sha: params.commit_sha,
            branch: params.branch,
            build_result,
            stage_name: params.stage_name,
            stage_status,
            duration_ms: params.duration_ms,
            build_url: params.build_url,
            correlation_id: params.correlation_id,
            actor: params.actor,
            backfilled: params.backfilled,
            reconciled: params.reconciled,
            completion_time_estimated: params.completion_time_estimated,
            started_at,
            action_id: params.action_id,
            branch_scope: params.branch_scope,
        })
    }

    /// Rebuild from a semantic payload (the intent drain's
    /// JenkinsEventEmit(**payload) reconstruction).
    pub fn from_payload(payload: &Value) -> Result<Self, String> {
        let text = |key: &str| payload[key].as_str().map(str::to_string);
        let int = |key: &str| payload[key].as_i64();
        JenkinsEventEmit::create(JenkinsEventEmitParams {
            project_alias: text("project_alias").unwrap_or_default(),
            jenkins_instance: text("jenkins_instance").unwrap_or_default(),
            job_name: text("job_name").unwrap_or_default(),
            delivery_id: text("delivery_id").unwrap_or_default(),
            event_kind: text("event_kind").unwrap_or_default(),
            occurred_at: text("occurred_at").unwrap_or_default(),
            summary: text("summary").unwrap_or_default(),
            build_number: int("build_number"),
            queue_id: int("queue_id"),
            commit_sha: text("commit_sha"),
            branch: text("branch"),
            build_result: text("build_result"),
            stage_name: text("stage_name"),
            stage_status: text("stage_status"),
            duration_ms: int("duration_ms"),
            build_url: text("build_url"),
            correlation_id: text("correlation_id"),
            actor: text("actor"),
            backfilled: payload["backfilled"] == Value::Bool(true),
            reconciled: payload["reconciled"] == Value::Bool(true),
            completion_time_estimated: payload["completion_time_estimated"] == Value::Bool(true),
            started_at: text("started_at"),
            action_id: text("action_id"),
            branch_scope: text("branch_scope"),
        })
    }

    pub fn semantic_payload(&self) -> Value {
        let mut payload = Map::new();
        let entries: Vec<(&str, Value)> = vec![
            ("project_alias", json!(self.project_alias)),
            ("jenkins_instance", json!(self.jenkins_instance)),
            ("job_name", json!(self.job_name)),
            ("delivery_id", json!(self.delivery_id)),
            ("event_kind", json!(self.event_kind.value())),
            ("build_number", json!(self.build_number)),
            ("queue_id", json!(self.queue_id)),
            ("commit_sha", json!(self.commit_sha)),
            ("branch", json!(self.branch)),
            (
                "build_result",
                json!(self.build_result.map(|result| result.value())),
            ),
            ("stage_name", json!(self.stage_name)),
            (
                "stage_status",
                json!(self.stage_status.map(|status| status.value())),
            ),
            ("duration_ms", json!(self.duration_ms)),
            ("build_url", json!(self.build_url)),
            ("summary", json!(self.summary)),
            ("correlation_id", json!(self.correlation_id)),
            ("occurred_at", json!(self.occurred_at)),
            ("actor", json!(self.actor)),
            ("backfilled", json!(self.backfilled)),
            ("reconciled", json!(self.reconciled)),
            (
                "completion_time_estimated",
                json!(self.completion_time_estimated),
            ),
            ("started_at", json!(self.started_at)),
        ];
        for (key, value) in entries {
            payload.insert(key.to_string(), value);
        }
        if let Some(action_id) = &self.action_id {
            payload.insert("action_id".to_string(), json!(action_id));
        }
        if let Some(branch_scope) = &self.branch_scope {
            payload.insert("branch_scope".to_string(), json!(branch_scope));
        }
        Value::Object(payload)
    }

    pub fn payload_sha256(&self) -> String {
        sha256_canonical(&self.semantic_payload())
    }

    pub fn observation_key(&self) -> String {
        if let Some(build_number) = self.build_number {
            format!("build:{build_number}")
        } else {
            format!("queue:{}", self.queue_id.unwrap_or_default())
        }
    }

    pub fn to_wire_dict(&self, request_id: &str) -> Value {
        let mut payload = Map::new();
        payload.insert("kind".to_string(), json!("jenkins_event_emit"));
        payload.insert("request_id".to_string(), json!(request_id));
        payload.insert("project_alias".to_string(), json!(self.project_alias));
        payload.insert("jenkins_instance".to_string(), json!(self.jenkins_instance));
        payload.insert("job_name".to_string(), json!(self.job_name));
        payload.insert("delivery_id".to_string(), json!(self.delivery_id));
        payload.insert("event_kind".to_string(), json!(self.event_kind.value()));
        payload.insert("occurred_at".to_string(), json!(self.occurred_at));
        payload.insert("summary".to_string(), json!(self.summary));
        let optional: Vec<(&str, Value)> = vec![
            ("build_number", json!(self.build_number)),
            ("queue_id", json!(self.queue_id)),
            ("commit_sha", json!(self.commit_sha)),
            ("branch", json!(self.branch)),
            (
                "build_result",
                json!(self.build_result.map(|result| result.value())),
            ),
            ("stage_name", json!(self.stage_name)),
            (
                "stage_status",
                json!(self.stage_status.map(|status| status.value())),
            ),
            ("duration_ms", json!(self.duration_ms)),
            ("build_url", json!(self.build_url)),
            ("correlation_id", json!(self.correlation_id)),
            ("actor", json!(self.actor)),
            ("started_at", json!(self.started_at)),
            ("action_id", json!(self.action_id)),
            ("branch_scope", json!(self.branch_scope)),
        ];
        for (key, value) in optional {
            if !value.is_null() {
                payload.insert(key.to_string(), value);
            }
        }
        // Provenance flags are always present so a consumer
        // never mistakes an estimated or backfilled timestamp
        // for an observed one.
        payload.insert("backfilled".to_string(), json!(self.backfilled));
        payload.insert("reconciled".to_string(), json!(self.reconciled));
        payload.insert(
            "completion_time_estimated".to_string(),
            json!(self.completion_time_estimated),
        );
        Value::Object(payload)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct JenkinsEventRecord {
    pub event_id: String,
    pub owner_id: String,
    pub project_alias: String,
    pub sequence: i64,
    pub jenkins_instance: String,
    pub job_name: String,
    pub delivery_id: String,
    pub event_kind: JenkinsEventKind,
    pub occurred_at: String,
    pub received_at: String,
    pub summary: String,
    pub payload_sha256: String,
    pub build_number: Option<i64>,
    pub queue_id: Option<i64>,
    pub commit_sha: Option<String>,
    pub branch: Option<String>,
    pub build_result: Option<JenkinsBuildResult>,
    pub stage_name: Option<String>,
    pub stage_status: Option<JenkinsStageStatus>,
    pub duration_ms: Option<i64>,
    pub build_url: Option<String>,
    pub correlation_id: Option<String>,
    pub actor: Option<String>,
    pub backfilled: bool,
    pub reconciled: bool,
    pub completion_time_estimated: bool,
    pub started_at: Option<String>,
    pub action_id: Option<String>,
    pub branch_scope: Option<String>,
}

impl JenkinsEventRecord {
    pub fn observation_key(&self) -> String {
        if let Some(build_number) = self.build_number {
            format!("build:{build_number}")
        } else {
            format!("queue:{}", self.queue_id.unwrap_or_default())
        }
    }

    pub fn to_dict(&self) -> Value {
        let mut payload = Map::new();
        let entries: Vec<(&str, Value)> = vec![
            ("event_id", json!(self.event_id)),
            ("project_alias", json!(self.project_alias)),
            ("sequence", json!(self.sequence)),
            ("jenkins_instance", json!(self.jenkins_instance)),
            ("job_name", json!(self.job_name)),
            ("delivery_id", json!(self.delivery_id)),
            ("event_kind", json!(self.event_kind.value())),
            ("build_number", json!(self.build_number)),
            ("queue_id", json!(self.queue_id)),
            ("commit_sha", json!(self.commit_sha)),
            ("branch", json!(self.branch)),
            (
                "build_result",
                json!(self.build_result.map(|result| result.value())),
            ),
            ("stage_name", json!(self.stage_name)),
            (
                "stage_status",
                json!(self.stage_status.map(|status| status.value())),
            ),
            ("duration_ms", json!(self.duration_ms)),
            ("build_url", json!(self.build_url)),
            ("summary", json!(self.summary)),
            ("correlation_id", json!(self.correlation_id)),
            ("occurred_at", json!(self.occurred_at)),
            ("received_at", json!(self.received_at)),
            ("payload_sha256", json!(self.payload_sha256)),
            ("actor", json!(self.actor)),
            ("backfilled", json!(self.backfilled)),
            ("reconciled", json!(self.reconciled)),
            (
                "completion_time_estimated",
                json!(self.completion_time_estimated),
            ),
            ("started_at", json!(self.started_at)),
        ];
        for (key, value) in entries {
            payload.insert(key.to_string(), value);
        }
        if let Some(action_id) = &self.action_id {
            payload.insert("action_id".to_string(), json!(action_id));
        }
        if let Some(branch_scope) = &self.branch_scope {
            payload.insert("branch_scope".to_string(), json!(branch_scope));
        }
        Value::Object(payload)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct JenkinsDeliveryRecord {
    pub delivery_row_id: String,
    pub event_id: String,
    pub owner_id: String,
    pub project_alias: String,
    pub event_sequence: i64,
    pub consumer_name: String,
    pub status: String,
    pub attempt_count: i64,
    pub max_attempts: i64,
    pub next_attempt_at: String,
    pub created_at: String,
    pub updated_at: String,
    pub worker_id: Option<String>,
    pub lease_token: Option<String>,
    pub lease_expires_at: Option<String>,
    pub last_error: Option<String>,
    pub receipt_digest: Option<String>,
    pub consumed_at: Option<String>,
}

impl JenkinsDeliveryRecord {
    /// API-safe delivery projection (intentionally omits the
    /// internal lease token field).
    pub fn to_public_dict(&self) -> Value {
        json!({
            "delivery_row_id": self.delivery_row_id,
            "event_id": self.event_id,
            "project_alias": self.project_alias,
            "event_sequence": self.event_sequence,
            "consumer_name": self.consumer_name,
            "status": self.status,
            "attempt_count": self.attempt_count,
            "max_attempts": self.max_attempts,
            "worker_id": self.worker_id,
            "lease_expires_at": self.lease_expires_at,
            "next_attempt_at": self.next_attempt_at,
            "last_error": self.last_error,
            "receipt_digest": self.receipt_digest,
            "consumed_at": self.consumed_at,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConsumptionReceipt {
    pub consumer_name: String,
    pub event_id: String,
    pub receipt_digest: String,
    pub observation_key: Option<String>,
}

impl ConsumptionReceipt {
    pub fn create(
        consumer_name: &str,
        event_id: &str,
        receipt_digest: &str,
        observation_key: Option<&str>,
    ) -> Result<Self, String> {
        validate_identifier(consumer_name, "consumer_name")?;
        if !is_uuid36(event_id) {
            return Err("Invalid Jenkins receipt event_id".to_string());
        }
        validate_sha256(receipt_digest, "receipt_digest")?;
        if let Some(key) = observation_key {
            validate_bounded_text(key, 128, "observation_key")?;
        }
        Ok(ConsumptionReceipt {
            consumer_name: consumer_name.to_string(),
            event_id: event_id.to_string(),
            receipt_digest: receipt_digest.to_string(),
            observation_key: observation_key.map(str::to_string),
        })
    }
}
