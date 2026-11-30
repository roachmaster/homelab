use std::collections::BTreeSet;

use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::feedback::validate_findings;
use crate::operator_dtos::MAX_REVISION;
use crate::pinned_recipe::VALID_MODES;
use crate::work_error::WorkError;

use super::*;

pub(super) fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub(super) fn is_idempotency_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

pub(super) fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

pub(super) fn is_uuid36(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
            }
        })
}

pub(super) fn text_field(
    value: &Value,
    max_bytes: usize,
    allow_empty: bool,
) -> Result<String, WorkError> {
    let text = value.as_str().ok_or_else(invalid_request)?;
    if !allow_empty && text.trim().is_empty() {
        return Err(invalid_request());
    }
    if text.len() > max_bytes {
        return Err(invalid_request());
    }
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
    {
        return Err(invalid_request());
    }
    Ok(text.to_string())
}

pub(super) fn int_range(value: &Value, low: i64, high: i64) -> Result<i64, WorkError> {
    let number = value.as_i64().ok_or_else(invalid_request)?;
    if value.as_f64().map(|f| f.fract() != 0.0).unwrap_or(false) {
        return Err(invalid_request());
    }
    if !(low..=high).contains(&number) {
        return Err(invalid_request());
    }
    Ok(number)
}

pub(super) fn result_cursor(value: &Value) -> Result<Option<String>, WorkError> {
    if value.is_null() {
        return Ok(None);
    }
    let text = value.as_str().ok_or_else(invalid_request)?;
    if text.len() > 86 || !text.is_ascii() {
        return Err(invalid_request());
    }
    let (hash, offset) = text.split_once('.').ok_or_else(invalid_request)?;
    if !is_hex(hash, 64) {
        return Err(invalid_request());
    }
    let offset_ok = offset == "0"
        || (!offset.starts_with('0')
            && offset.len() <= 8
            && offset.chars().all(|c| c.is_ascii_digit()));
    if !offset_ok {
        return Err(invalid_request());
    }
    Ok(Some(text.to_string()))
}

pub(super) struct Body<'a> {
    map: &'a Map<String, Value>,
}

impl<'a> Body<'a> {
    pub(super) fn keys(&self) -> BTreeSet<&str> {
        self.map.keys().map(String::as_str).collect()
    }

    pub(super) fn require_keys(
        &self,
        required: &[&str],
        optional: &[&str],
    ) -> Result<(), WorkError> {
        let keys = self.keys();
        let required_set: BTreeSet<&str> = required.iter().copied().collect();
        let allowed: BTreeSet<&str> = required_set
            .union(&optional.iter().copied().collect())
            .copied()
            .collect();
        if !required_set.is_subset(&keys) || !keys.is_subset(&allowed) {
            return Err(invalid_request());
        }
        Ok(())
    }

    pub(super) fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key)
    }

    pub(super) fn identifier(&self, key: &str) -> Result<String, WorkError> {
        let value = self.map.get(key).ok_or_else(invalid_request)?;
        let text = value.as_str().ok_or_else(invalid_request)?;
        if !is_identifier(text) {
            return Err(invalid_request());
        }
        Ok(text.to_string())
    }

    pub(super) fn idempotency_key(&self, key: &str) -> Result<String, WorkError> {
        let value = self.map.get(key).ok_or_else(invalid_request)?;
        let text = value.as_str().ok_or_else(invalid_request)?;
        if !is_idempotency_key(text) {
            return Err(invalid_request());
        }
        Ok(text.to_string())
    }

    pub(super) fn uuid(&self, key: &str) -> Result<Uuid, WorkError> {
        let value = self.map.get(key).ok_or_else(invalid_request)?;
        let text = value.as_str().ok_or_else(invalid_request)?;
        if !is_uuid36(text) {
            return Err(invalid_request());
        }
        Uuid::parse_str(text).map_err(|_| invalid_request())
    }

    pub(super) fn revision(&self, key: &str) -> Result<i64, WorkError> {
        let value = self.map.get(key).ok_or_else(invalid_request)?;
        int_range(value, 0, MAX_REVISION)
    }

    pub(super) fn text(
        &self,
        key: &str,
        max_bytes: usize,
        allow_empty: bool,
    ) -> Result<String, WorkError> {
        let value = self.map.get(key).ok_or_else(invalid_request)?;
        text_field(value, max_bytes, allow_empty)
    }

    pub(super) fn boolean(&self, key: &str) -> Result<bool, WorkError> {
        match self.map.get(key) {
            None => Ok(false),
            Some(value) => value.as_bool().ok_or_else(invalid_request),
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkSubmit {
    pub delivery_admission: Option<crate::work_requests::DeliveryAdmission>,
    pub project_alias: String,
    pub base_revision: String,
    pub mode: String,
    pub agent_profile: String,
    pub prompt: String,
    pub acceptance_criteria: String,
    pub idempotency_key: String,
    pub auto_repair: bool,
    pub workflow_policy_digest: Option<String>,
    pub workflow_policy_id: Option<Uuid>,
    pub task_kind: String,
    pub defect: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct WorkCancel {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub idempotency_key: String,
}

#[derive(Debug, Clone)]
pub struct WorkAccept {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub idempotency_key: String,
    pub review_note: String,
}

#[derive(Debug, Clone)]
pub struct WorkResume {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub idempotency_key: String,
    pub agent_profile: String,
    pub reconciliation_receipt_id: Uuid,
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct WorkPlanDecide {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub plan_attempt_id: Uuid,
    pub plan_sha256: String,
    pub decision: String,
    pub agent_profile: String,
    pub idempotency_key: String,
    pub note: String,
    pub auto_repair: bool,
}

#[derive(Debug, Clone)]
pub struct WorkReviewDecide {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub idempotency_key: String,
    pub note: String,
    pub review_id: Uuid,
    pub decision: String,
    pub agent_profile: String,
    pub findings: Value,
    pub verified_finding_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct WorkRepair {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub idempotency_key: String,
    pub note: String,
    pub candidate_commit: String,
    pub agent_profile: String,
    pub findings: Value,
}

#[derive(Debug, Clone)]
pub struct WorkPublicationRetry {
    pub project_alias: String,
    pub task_id: Uuid,
    pub expected_revision: i64,
    pub idempotency_key: String,
    pub note: String,
    pub publication_id: Uuid,
    pub candidate_commit: String,
}

#[derive(Debug, Clone)]
pub enum WorkCommand {
    Catalog,
    CatalogWithWorkflowOptions,
    Submit(WorkSubmit),
    Get {
        project_alias: String,
        task_id: Uuid,
    },
    List {
        project_alias: String,
        status_filter: Option<String>,
        limit: i64,
        cursor: Option<Uuid>,
        task_kind_filter: Option<String>,
    },
    Events {
        project_alias: String,
        task_id: Uuid,
        after_sequence: i64,
        limit: i64,
    },
    Cancel(WorkCancel),
    Result {
        project_alias: String,
        task_id: Uuid,
        attempt_id: Uuid,
        cursor: Option<String>,
        limit_bytes: i64,
    },
    Accept(WorkAccept),
    Resume(WorkResume),
    PlanDecide(WorkPlanDecide),
    ReviewDecide(WorkReviewDecide),
    Repair(WorkRepair),
    PublicationRetry(WorkPublicationRetry),
    CicdStageLog {
        project_alias: String,
        task_id: Uuid,
        correlation_id: Uuid,
        action_id: Uuid,
        stage_id: String,
        view: String,
        cursor: Option<String>,
        limit_bytes: i64,
    },
}

const BASE_KEYS: [&str; 3] = ["kind", "request_id", "project_alias"];

pub(super) fn findings_field(body: &Body<'_>, required: bool) -> Result<Value, WorkError> {
    match body.get("findings") {
        None => {
            if required {
                Err(invalid_request())
            } else {
                Ok(json!([]))
            }
        }
        Some(value) => {
            let validated = validate_findings(value, true).map_err(|_| invalid_request())?;
            Ok(Value::Array(validated))
        }
    }
}

/// Strict body decoding (work_api.decode). The body must be a JSON
/// object whose request_id equals the header correlation.
pub fn decode(
    route: WorkDestination,
    correlation: &str,
    body: &Value,
) -> Result<WorkCommand, WorkError> {
    let map = body.as_object().ok_or_else(invalid_request)?;
    if map.get("request_id").and_then(Value::as_str) != Some(correlation) {
        return Err(invalid_request());
    }
    let body = Body { map };
    let kind = map
        .get("kind")
        .and_then(Value::as_str)
        .ok_or_else(invalid_request)?;
    match route {
        WorkDestination::Catalog => {
            if kind != "work_catalog" {
                return Err(invalid_request());
            }
            body.require_keys(&["kind", "request_id"], &["workflow_options_version"])?;
            match map.get("workflow_options_version") {
                None => Ok(WorkCommand::Catalog),
                Some(version) if version.as_i64() == Some(1) => {
                    Ok(WorkCommand::CatalogWithWorkflowOptions)
                }
                Some(_) => Err(invalid_request()),
            }
        }
        WorkDestination::Submit => {
            if kind != "work_submit" {
                return Err(invalid_request());
            }
            let mut required = BASE_KEYS.to_vec();
            required.extend([
                "base_revision",
                "mode",
                "agent_profile",
                "prompt",
                "acceptance_criteria",
                "idempotency_key",
            ]);
            body.require_keys(
                &required,
                &[
                    "auto_repair",
                    "workflow_policy_digest",
                    "workflow_policy_id",
                    "task_kind",
                    "defect",
                ],
            )?;
            let base_revision = body.text("base_revision", 40, false)?;
            if !is_hex(&base_revision, 40) {
                return Err(invalid_request());
            }
            let mode = body.identifier("mode")?;
            if !VALID_MODES.contains(&mode.as_str()) {
                return Err(invalid_request());
            }
            let workflow_policy_digest = match body.get("workflow_policy_digest") {
                None => None,
                Some(value) => {
                    let text = text_field(value, 64, false)?;
                    if !is_hex(&text, 64) {
                        return Err(invalid_request());
                    }
                    Some(text)
                }
            };
            let workflow_policy_id = match body.get("workflow_policy_id") {
                None => None,
                Some(_) => Some(body.uuid("workflow_policy_id")?),
            };
            let task_kind = match body.get("task_kind") {
                None => "feature".to_string(),
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| WorkError::rejected(400, "invalid_request:defect.task_kind"))?
                    .to_string(),
            };
            let defect = crate::defect::validate_defect(&task_kind, body.get("defect"))?;
            Ok(WorkCommand::Submit(WorkSubmit {
                project_alias: body.identifier("project_alias")?,
                base_revision,
                mode,
                agent_profile: body.identifier("agent_profile")?,
                prompt: body.text("prompt", MAX_PROMPT_BYTES, false)?,
                acceptance_criteria: body.text(
                    "acceptance_criteria",
                    MAX_ACCEPTANCE_BYTES,
                    false,
                )?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
                auto_repair: body.boolean("auto_repair")?,
                workflow_policy_digest,
                workflow_policy_id,
                task_kind,
                defect,
                delivery_admission: None,
            }))
        }
        WorkDestination::Get => {
            body.require_keys(&BASE_KEYS, &["task_id"])?;
            if !body.keys().contains("task_id") {
                return Err(invalid_request());
            }
            Ok(WorkCommand::Get {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
            })
        }
        WorkDestination::List => {
            body.require_keys(
                &BASE_KEYS,
                &["status_filter", "limit", "cursor", "task_kind_filter"],
            )?;
            let status_filter = match body.get("status_filter") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let text = value.as_str().ok_or_else(invalid_request)?;
                    if !VALID_STATUS_FILTERS.contains(&text) {
                        return Err(invalid_request());
                    }
                    Some(text.to_string())
                }
            };
            let limit = match body.get("limit") {
                None => 20,
                Some(value) => int_range(value, 1, 50)?,
            };
            let cursor = match body.get("cursor") {
                None | Some(Value::Null) => None,
                Some(_) => Some(body.uuid("cursor")?),
            };
            let task_kind_filter = match body.get("task_kind_filter") {
                None | Some(Value::Null) => None,
                Some(value) => {
                    let text = value.as_str().ok_or_else(|| {
                        WorkError::rejected(400, "invalid_request:defect.task_kind_filter")
                    })?;
                    if !matches!(text, "feature" | "defect") {
                        return Err(WorkError::rejected(
                            400,
                            "invalid_request:defect.task_kind_filter",
                        ));
                    }
                    Some(text.to_string())
                }
            };
            Ok(WorkCommand::List {
                project_alias: body.identifier("project_alias")?,
                status_filter,
                limit,
                cursor,
                task_kind_filter,
            })
        }
        WorkDestination::Events => {
            body.require_keys(&BASE_KEYS, &["task_id", "after_sequence", "limit"])?;
            if !body.keys().contains("task_id") {
                return Err(invalid_request());
            }
            let after_sequence = match body.get("after_sequence") {
                None => 0,
                Some(value) => int_range(value, 0, MAX_REVISION)?,
            };
            let limit = match body.get("limit") {
                None => 50,
                Some(value) => int_range(value, 1, 100)?,
            };
            Ok(WorkCommand::Events {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                after_sequence,
                limit,
            })
        }
        WorkDestination::Cancel => {
            let mut required = BASE_KEYS.to_vec();
            required.extend(["task_id", "expected_revision", "idempotency_key"]);
            body.require_keys(&required, &[])?;
            Ok(WorkCommand::Cancel(WorkCancel {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                expected_revision: body.revision("expected_revision")?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
            }))
        }
        WorkDestination::Result => {
            body.require_keys(
                &BASE_KEYS,
                &["task_id", "attempt_id", "cursor", "limit_bytes"],
            )?;
            if !body.keys().contains("task_id") || !body.keys().contains("attempt_id") {
                return Err(invalid_request());
            }
            let cursor = match body.get("cursor") {
                None => None,
                Some(value) => result_cursor(value)?,
            };
            let limit_bytes = match body.get("limit_bytes") {
                None => RESULT_DEFAULT_LIMIT_BYTES,
                Some(value) => int_range(value, RESULT_MIN_LIMIT_BYTES, RESULT_MAX_LIMIT_BYTES)?,
            };
            Ok(WorkCommand::Result {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                attempt_id: body.uuid("attempt_id")?,
                cursor,
                limit_bytes,
            })
        }
        WorkDestination::Accept => {
            body.require_keys(
                &BASE_KEYS,
                &[
                    "task_id",
                    "expected_revision",
                    "idempotency_key",
                    "review_note",
                ],
            )?;
            if !body.keys().contains("task_id")
                || !body.keys().contains("expected_revision")
                || !body.keys().contains("idempotency_key")
            {
                return Err(invalid_request());
            }
            let review_note = match body.get("review_note") {
                None => String::new(),
                Some(value) => text_field(value, MAX_NOTE_BYTES, true)?,
            };
            Ok(WorkCommand::Accept(WorkAccept {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                expected_revision: body.revision("expected_revision")?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
                review_note,
            }))
        }
        WorkDestination::Resume => {
            body.require_keys(
                &BASE_KEYS,
                &[
                    "task_id",
                    "expected_revision",
                    "idempotency_key",
                    "agent_profile",
                    "reconciliation_receipt_id",
                    "note",
                ],
            )?;
            for key in [
                "task_id",
                "expected_revision",
                "idempotency_key",
                "agent_profile",
                "reconciliation_receipt_id",
            ] {
                if !body.keys().contains(key) {
                    return Err(invalid_request());
                }
            }
            let note = match body.get("note") {
                None => String::new(),
                Some(value) => text_field(value, MAX_NOTE_BYTES, true)?,
            };
            Ok(WorkCommand::Resume(WorkResume {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                expected_revision: body.revision("expected_revision")?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
                agent_profile: body.identifier("agent_profile")?,
                reconciliation_receipt_id: body.uuid("reconciliation_receipt_id")?,
                note,
            }))
        }
        WorkDestination::PlanDecide => {
            body.require_keys(
                &BASE_KEYS,
                &[
                    "task_id",
                    "expected_revision",
                    "plan_attempt_id",
                    "plan_sha256",
                    "decision",
                    "agent_profile",
                    "idempotency_key",
                    "note",
                    "auto_repair",
                ],
            )?;
            for key in [
                "task_id",
                "expected_revision",
                "plan_attempt_id",
                "plan_sha256",
                "decision",
                "agent_profile",
                "idempotency_key",
            ] {
                if !body.keys().contains(key) {
                    return Err(invalid_request());
                }
            }
            let decision = body.identifier("decision")?;
            if !["resume", "revise", "cancel"].contains(&decision.as_str()) {
                return Err(invalid_request());
            }
            let plan_sha256 = body.text("plan_sha256", 64, false)?;
            if !is_hex(&plan_sha256, 64) {
                return Err(invalid_request());
            }
            let note = match body.get("note") {
                None => String::new(),
                Some(value) => text_field(value, MAX_NOTE_BYTES, decision != "revise")?,
            };
            Ok(WorkCommand::PlanDecide(WorkPlanDecide {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                expected_revision: body.revision("expected_revision")?,
                plan_attempt_id: body.uuid("plan_attempt_id")?,
                plan_sha256,
                decision,
                agent_profile: body.identifier("agent_profile")?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
                note,
                auto_repair: body.boolean("auto_repair")?,
            }))
        }
        WorkDestination::ReviewDecide => {
            let mut required = BASE_KEYS.to_vec();
            required.extend(["task_id", "expected_revision", "idempotency_key", "note"]);
            body.require_keys(
                &required,
                &[
                    "review_id",
                    "decision",
                    "agent_profile",
                    "findings",
                    "verified_finding_ids",
                ],
            )?;
            for key in ["review_id", "decision", "agent_profile"] {
                if !body.keys().contains(key) {
                    return Err(invalid_request());
                }
            }
            let decision = body.identifier("decision")?;
            if ![
                "approve",
                "repair",
                "escalate",
                "retry_infrastructure",
                "cancel",
            ]
            .contains(&decision.as_str())
            {
                return Err(invalid_request());
            }
            let verified_finding_ids = match body.get("verified_finding_ids") {
                None => Vec::new(),
                Some(value) => {
                    let items = value.as_array().ok_or_else(invalid_request)?;
                    if items.len() > 32 {
                        return Err(invalid_request());
                    }
                    let mut ids = Vec::new();
                    for item in items {
                        let text = item.as_str().ok_or_else(invalid_request)?;
                        if !is_identifier(text) || ids.contains(&text.to_string()) {
                            return Err(invalid_request());
                        }
                        ids.push(text.to_string());
                    }
                    ids
                }
            };
            Ok(WorkCommand::ReviewDecide(WorkReviewDecide {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                expected_revision: body.revision("expected_revision")?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
                note: body.text("note", MAX_NOTE_BYTES, true)?,
                review_id: body.uuid("review_id")?,
                decision,
                agent_profile: body.identifier("agent_profile")?,
                findings: findings_field(&body, false)?,
                verified_finding_ids,
            }))
        }
        WorkDestination::Repair => {
            let mut required = BASE_KEYS.to_vec();
            required.extend([
                "task_id",
                "expected_revision",
                "idempotency_key",
                "note",
                "candidate_commit",
                "agent_profile",
                "findings",
            ]);
            body.require_keys(&required, &[])?;
            let candidate_commit = body.text("candidate_commit", 40, false)?;
            if !is_hex(&candidate_commit, 40) {
                return Err(invalid_request());
            }
            Ok(WorkCommand::Repair(WorkRepair {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                expected_revision: body.revision("expected_revision")?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
                note: body.text("note", MAX_NOTE_BYTES, true)?,
                candidate_commit,
                agent_profile: body.identifier("agent_profile")?,
                findings: findings_field(&body, true)?,
            }))
        }
        WorkDestination::PublicationRetry => {
            let mut required = BASE_KEYS.to_vec();
            required.extend([
                "task_id",
                "expected_revision",
                "idempotency_key",
                "note",
                "publication_id",
                "candidate_commit",
            ]);
            body.require_keys(&required, &[])?;
            let candidate_commit = body.text("candidate_commit", 40, false)?;
            if !is_hex(&candidate_commit, 40) {
                return Err(invalid_request());
            }
            Ok(WorkCommand::PublicationRetry(WorkPublicationRetry {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                expected_revision: body.revision("expected_revision")?,
                idempotency_key: body.idempotency_key("idempotency_key")?,
                note: body.text("note", MAX_NOTE_BYTES, true)?,
                publication_id: body.uuid("publication_id")?,
                candidate_commit,
            }))
        }
        WorkDestination::CicdStageLog => {
            body.require_keys(
                &BASE_KEYS,
                &[
                    "task_id",
                    "correlation_id",
                    "action_id",
                    "stage_id",
                    "view",
                    "cursor",
                    "limit_bytes",
                ],
            )?;
            for key in ["task_id", "correlation_id", "action_id", "stage_id", "view"] {
                if !body.keys().contains(key) {
                    return Err(invalid_request());
                }
            }
            let view = body.identifier("view")?;
            if !["errors", "tests", "console"].contains(&view.as_str()) {
                return Err(invalid_request());
            }
            let cursor = match body.get("cursor") {
                None | Some(Value::Null) => None,
                Some(value) => Some(value.as_str().ok_or_else(invalid_request)?.to_string()),
            };
            let limit_bytes = match body.get("limit_bytes") {
                None => 32768,
                Some(value) => int_range(value, 1, 32768)?,
            };
            Ok(WorkCommand::CicdStageLog {
                project_alias: body.identifier("project_alias")?,
                task_id: body.uuid("task_id")?,
                correlation_id: body.uuid("correlation_id")?,
                action_id: body.uuid("action_id")?,
                stage_id: body.identifier("stage_id")?,
                view,
                cursor,
                limit_bytes,
            })
        }
    }
}

// ---------------------------------------------------------------------
// Host ports the wire layer needs beyond the bridge ports
