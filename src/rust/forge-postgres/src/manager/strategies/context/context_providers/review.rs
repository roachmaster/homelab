//! Validates the admitted review attempt and attaches selected build evidence.

use forge_work::feedback::validate_feedback;
use forge_work::handoff_context::{parse_author_handoff, AuthorHandoffContext};
use forge_work::recovery_contract::validate_recovery_note;
use forge_work::worker::contexts::ReviewContext;
use forge_work::worker::error::WorkerError;
use forge_work::worker::lease::Lease;
use forge_work::worker::ports_runtime::GitRunner;
use forge_work::worker::ports_worker::{ReviewContextFailure, ReviewContextPort};
use forge_work::worker::workspace::WorkspaceLease;
use serde_json::{json, Value};

use super::build::{BuildContextProvider, BuildFailure};
use super::lease::lease_as_value;
use crate::candidate_source::linked_candidate_input;
use crate::worker::WorkerApi;
use crate::worker_adapter::{lease_to_claim, map_err};

pub(super) const REVIEW_MESSAGE: &str = "Review feedback does not match the admitted attempt.";

fn review_failure() -> ReviewContextFailure {
    ReviewContextFailure::Other(WorkerError::protocol(REVIEW_MESSAGE))
}

pub struct ReviewContextProvider {
    api: WorkerApi,
    build_provider: Option<BuildContextProvider>,
    git: Box<dyn GitRunner + Send>,
}

impl ReviewContextProvider {
    pub fn new(
        api: WorkerApi,
        build_provider: Option<BuildContextProvider>,
        git: Box<dyn GitRunner + Send>,
    ) -> Self {
        Self {
            api,
            build_provider,
            git,
        }
    }
}

impl ReviewContextPort for ReviewContextProvider {
    fn acquire(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
    ) -> Result<Option<ReviewContext>, ReviewContextFailure> {
        if lease.resume_attempt_id.is_none()
            && lease.feedback_id.is_none()
            && lease.feedback_sha256.is_none()
        {
            return Ok(None);
        }
        let claim = lease_to_claim(lease).map_err(ReviewContextFailure::Other)?;
        let envelope = self
            .api
            .read_feedback(&claim)
            .map_err(|error| ReviewContextFailure::Other(map_err(error)))?;
        let mut context = validate_review_context(lease, workspace, envelope, &mut *self.git)
            .map_err(|_| review_failure())?;
        if let (Some(build), Some(current)) = (&mut self.build_provider, &mut context) {
            if current.feedback_id.is_some() {
                match build.acquire(lease, current) {
                    Ok(Some(evidence)) => current.build = Some(evidence),
                    Ok(None) => {}
                    Err(BuildFailure::Io(_)) => {
                        return Err(ReviewContextFailure::DeliveryUnavailable)
                    }
                    Err(BuildFailure::Invalid(_)) => return Err(review_failure()),
                }
            }
        }
        Ok(context)
    }
}

pub(super) fn validate_review_context(
    lease: &Lease,
    workspace: &WorkspaceLease,
    envelope: Option<Value>,
    git: &mut dyn GitRunner,
) -> Result<Option<ReviewContext>, WorkerError> {
    let invalid = || WorkerError::protocol(REVIEW_MESSAGE);
    let expected_id = lease.feedback_id.as_deref();
    let expected_digest = lease.feedback_sha256.as_deref();
    let Some(envelope) = envelope else {
        if expected_id.is_none() && expected_digest.is_none() {
            return Ok(None);
        }
        return Err(invalid());
    };
    let object = envelope
        .as_object()
        .filter(|object| {
            (object.len() == 3 || object.len() == 4)
                && ["feedback", "feedback_json", "legacy_resume_note"]
                    .iter()
                    .all(|key| object.contains_key(*key))
                && object.keys().all(|key| {
                    [
                        "feedback",
                        "feedback_json",
                        "legacy_resume_note",
                        "author_handoff",
                    ]
                    .contains(&key.as_str())
                })
        })
        .ok_or_else(invalid)?;
    let note = object["legacy_resume_note"]
        .as_str()
        .filter(|note| {
            note.len() <= 2048
                && !note
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
                && !forge_work::validation::contains_secret(note)
        })
        .ok_or_else(invalid)?
        .to_string();
    let feedback = &object["feedback"];
    if feedback.is_null() {
        if object.contains_key("author_handoff") {
            return Err(invalid());
        }
        if !object["feedback_json"].is_null() || expected_id.is_some() || expected_digest.is_some()
        {
            return Err(invalid());
        }
        if note.is_empty() {
            return Ok(None);
        }
        let content = forge_work::canonical::loose_json(&json!({"legacy_resume_note": note}));
        let sha = forge_work::canonical::sha256_hex(content.as_bytes());
        return Ok(Some(ReviewContext {
            content: content.into_bytes(),
            sha256: sha,
            feedback_id: None,
            finding_ids: Vec::new(),
            legacy_resume_note: note,
            build: None,
            author_handoff: None,
        }));
    }
    let expected_id = expected_id
        .filter(|id| crate::candidate_source::is_canonical_uuid_str(id))
        .ok_or_else(invalid)?;
    let expected_digest = expected_digest
        .filter(|digest| forge_work::validation::is_digest(&json!(digest)))
        .ok_or_else(invalid)?;
    let raw = object["feedback_json"].as_str().ok_or_else(invalid)?;
    let encoded = raw.as_bytes();
    if encoded.is_empty()
        || encoded.len() > 65536
        || forge_work::canonical::sha256_hex(encoded) != expected_digest
    {
        return Err(invalid());
    }
    let parsed = forge_work::strict_json::parse_strict(raw).map_err(|_| invalid())?;
    if parsed != *feedback {
        return Err(invalid());
    }
    let typed = validate_feedback(&parsed).map_err(|_| invalid())?;
    let mut handoff: Option<AuthorHandoffContext> = None;
    let mut handoff_raw: Option<Value> = None;
    if let Some(handoff_value) = object.get("author_handoff") {
        let parsed_handoff = parse_author_handoff(
            handoff_value,
            &lease_as_value(lease),
            typed["agent_profile"].as_str().unwrap_or_default(),
            "build",
        )
        .map_err(|_| invalid())?;
        let AuthorHandoffContext::Build(build) = &parsed_handoff else {
            return Err(invalid());
        };
        if typed["agent_profile"].as_str() == Some(lease.agent_profile.as_str())
            || build.parent_attempt_id != typed["parent_attempt_id"].as_str().unwrap_or_default()
            || build.feedback_workspace_digest
                != typed["workspace_digest"].as_str().unwrap_or_default()
        {
            return Err(invalid());
        }
        handoff = Some(parsed_handoff);
        handoff_raw = Some(handoff_value.clone());
    }
    if typed["feedback_id"].as_str() != Some(expected_id)
        || typed["task_id"].as_str() != Some(lease.task_id.as_str())
        || (typed["agent_profile"].as_str() != Some(lease.agent_profile.as_str())
            && handoff.is_none())
        || typed["disposition"].as_str() != Some("repair")
    {
        return Err(invalid());
    }
    let expected_plan = lease
        .plan_decision_id
        .as_deref()
        .or(lease.scope_plan_decision_id.as_deref());
    if let Some(expected_plan) = expected_plan {
        if typed["plan_decision_id"].as_str() != Some(expected_plan) {
            return Err(invalid());
        }
    }
    let digest_kind = typed["workspace_digest_kind"].as_str();
    let candidate_input = linked_candidate_input(lease, typed["candidate_commit"].as_str());
    let actual_digest = match digest_kind {
        Some("candidate_tree") => {
            if !candidate_input {
                return Err(invalid());
            }
            workspace.source_digest(git)?
        }
        Some("native_receipt") => workspace.digest(git)?,
        Some(_) => return Err(invalid()),
        None => {
            if candidate_input {
                workspace.source_digest(git)?
            } else {
                workspace.digest(git)?
            }
        }
    };
    if workspace.task_id != lease.task_id || workspace.base_revision != lease.base_revision {
        return Err(invalid());
    }
    if let Some(AuthorHandoffContext::Build(build)) = &handoff {
        if workspace.digest(git)? != build.resume_workspace_digest {
            return Err(invalid());
        }
    } else if actual_digest != typed["workspace_digest"].as_str().unwrap_or_default() {
        return Err(invalid());
    }
    if lease.resume_attempt_id.is_some() {
        match &handoff {
            Some(AuthorHandoffContext::Build(build)) => {
                if build.parent_attempt_id
                    != typed["parent_attempt_id"].as_str().unwrap_or_default()
                    || build.resume_attempt_id
                        != lease.resume_attempt_id.as_deref().unwrap_or_default()
                {
                    return Err(invalid());
                }
            }
            _ if digest_kind == Some("candidate_tree") => {
                if !candidate_input {
                    return Err(invalid());
                }
            }
            _ => {
                let note_ok = typed["workspace_digest"].as_str()
                    == lease.resume_workspace_digest.as_deref()
                    && (typed["parent_attempt_id"].as_str() == lease.resume_attempt_id.as_deref()
                        || validate_recovery_note(
                            &note,
                            &lease_as_value(lease),
                            &typed,
                            &|resource, backend, digest| {
                                forge_work::worker::policy::native_policy_digest(
                                    resource.unwrap_or_default(),
                                    backend.unwrap_or_default(),
                                )
                                .map(|expected| expected == digest.unwrap_or_default())
                                .unwrap_or(false)
                            },
                        ));
                if !note_ok {
                    return Err(invalid());
                }
            }
        }
    }
    // The shared DTO validator is the schema authority; the extra
    // secrecy walk protects the read-only model artifact.
    if !secret_free(&typed) {
        return Err(invalid());
    }
    let finding_ids: Vec<String> = typed["findings"]
        .as_array()
        .map(|findings| {
            findings
                .iter()
                .map(|finding| {
                    finding["finding_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(ReviewContext {
        content: encoded.to_vec(),
        sha256: expected_digest.to_string(),
        feedback_id: Some(expected_id.to_string()),
        finding_ids,
        legacy_resume_note: note,
        build: None,
        author_handoff: handoff_raw,
    }))
}

fn secret_free(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.values().all(secret_free),
        Value::Array(items) => items.iter().all(secret_free),
        Value::String(text) => !forge_work::validation::contains_secret(text),
        _ => true,
    }
}
