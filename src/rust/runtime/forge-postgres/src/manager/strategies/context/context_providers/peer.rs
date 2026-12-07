//! Retrieves peer review inputs and verifies workflow feedback bindings.

use forge_work::handoff_context::{parse_author_handoff, AuthorHandoffContext};
use forge_work::peer_review::{parse_review_target, parse_review_verdict};
use forge_work::worker::contexts::{PeerReviewContext, ReviewContext, WorkflowFeedbackContext};
use forge_work::worker::error::WorkerError;
use forge_work::worker::lease::Lease;
use forge_work::worker::ports_runtime::GitRunner;
use forge_work::worker::ports_worker::PeerContextPort;
use forge_work::worker::workspace::WorkspaceLease;
use serde_json::{json, Value};

use super::lease::lease_as_value;
use crate::candidate_source::{linked_candidate_input, PeerCandidateSource};
use crate::worker::WorkerApi;
use crate::worker_adapter::{lease_to_claim, map_err};

pub(super) fn peer_check(check: &str) -> WorkerError {
    WorkerError::protocol(check.to_string())
}

pub struct PeerContextProvider {
    api: WorkerApi,
    source_provider: Option<PeerCandidateSource>,
    git: Box<dyn GitRunner + Send>,
}

impl PeerContextProvider {
    pub fn new(
        api: WorkerApi,
        source_provider: Option<PeerCandidateSource>,
        git: Box<dyn GitRunner + Send>,
    ) -> Self {
        Self {
            api,
            source_provider,
            git,
        }
    }

    /// The _target binding: envelope shape, target parse, and the
    /// lease binding checks. Returns the parsed target (with its
    /// private context digest).
    fn target(&mut self, lease: &Lease) -> Result<Value, WorkerError> {
        let claim = lease_to_claim(lease)?;
        let envelope = self.api.read_review_target(&claim).map_err(map_err)?;
        Ok(self.target_from(lease, envelope)?.0)
    }

    fn target_from(
        &self,
        lease: &Lease,
        envelope: Option<Value>,
    ) -> Result<(Value, String), WorkerError> {
        let (Some(workflow_id), Some(review_id)) = (
            lease.workflow_id.as_deref(),
            lease.workflow_review_id.as_deref(),
        ) else {
            return Err(peer_check("peer.context_error"));
        };
        if !crate::candidate_source::is_canonical_uuid_str(workflow_id)
            || !crate::candidate_source::is_canonical_uuid_str(review_id)
        {
            return Err(peer_check("peer.context_error"));
        }
        let expected = lease.review_target_sha256.as_deref().unwrap_or_default();
        let envelope = envelope.ok_or_else(|| peer_check("peer.envelope"))?;
        let object = envelope
            .as_object()
            .filter(|object| {
                object.len() == 2
                    && object.contains_key("target_json")
                    && object.contains_key("target_sha256")
            })
            .ok_or_else(|| peer_check("peer.envelope"))?;
        if lease.mode != "review"
            || !forge_work::validation::is_digest(&json!(expected))
            || object["target_sha256"].as_str() != Some(expected)
            || !object["target_json"].is_string()
        {
            return Err(peer_check("peer.envelope"));
        }
        let target_json = object["target_json"].as_str().unwrap_or_default();
        let target = parse_review_target(target_json.as_bytes(), expected)
            .map_err(|error| peer_check(error.check.as_deref().unwrap_or("target.parse_error")))?;
        if target["workflow_id"].as_str() != Some(workflow_id)
            || target["workflow_review_id"].as_str() != Some(review_id)
            || target["reviewer_task_id"].as_str() != Some(lease.task_id.as_str())
            || target["reviewer_profile"].as_str() != Some(lease.agent_profile.as_str())
            || target["base_revision"].as_str() != Some(lease.base_revision.as_str())
            || forge_work::validation::contains_secret(target_json)
        {
            return Err(peer_check("peer.binding"));
        }
        Ok((target, target_json.to_string()))
    }
}

impl PeerContextPort for PeerContextProvider {
    fn prepare_source(&mut self, lease: &Lease) -> Result<(), WorkerError> {
        let target = self.target(lease)?;
        if target["target_kind"].as_str() == Some("code") {
            let Some(source) = &mut self.source_provider else {
                return Err(peer_check("peer.source_provider"));
            };
            source.ensure(lease, &target)?;
        }
        Ok(())
    }

    fn acquire(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
    ) -> Result<PeerReviewContext, WorkerError> {
        if lease.workflow_review_id.is_none() {
            if lease.review_target_sha256.is_some() {
                return Err(peer_check("peer.lease_binding"));
            }
            return Err(peer_check("peer.lease_binding"));
        }
        let claim = lease_to_claim(lease)?;
        let envelope = self.api.read_review_target(&claim).map_err(map_err)?;
        let (target, target_json) = self.target_from(lease, envelope)?;
        let source_digest = workspace.source_digest(&mut *self.git)?;
        if workspace.task_id != lease.task_id
            || workspace.base_revision != lease.base_revision
            || (target["target_kind"].as_str() == Some("code")
                && source_digest != target["workspace_digest"].as_str().unwrap_or_default())
        {
            return Err(peer_check("peer.workspace"));
        }
        Ok(PeerReviewContext {
            content: target_json.into_bytes(),
            sha256: lease.review_target_sha256.clone().unwrap_or_default(),
            workflow_id: lease.workflow_id.clone().unwrap_or_default(),
            workflow_review_id: lease.workflow_review_id.clone().unwrap_or_default(),
            target_kind: target["target_kind"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        })
    }

    fn acquire_feedback(
        &mut self,
        lease: &Lease,
        plan_context: Option<&Value>,
        feedback_context: Option<&ReviewContext>,
    ) -> Result<WorkflowFeedbackContext, WorkerError> {
        if lease.workflow_feedback_review_id.is_none() {
            if lease.workflow_feedback_sha256.is_some() {
                return Err(peer_check("feedback.lease_binding"));
            }
            return Err(peer_check("feedback.lease_binding"));
        }
        let claim = lease_to_claim(lease)?;
        let envelope = self.api.read_workflow_feedback(&claim).map_err(map_err)?;
        validate_workflow_feedback(lease, envelope, plan_context, feedback_context)
    }
}

pub(super) fn validate_workflow_feedback(
    lease: &Lease,
    envelope: Option<Value>,
    plan_context: Option<&Value>,
    feedback_context: Option<&ReviewContext>,
) -> Result<WorkflowFeedbackContext, WorkerError> {
    let result = validate_feedback_inner(lease, envelope, plan_context, feedback_context);
    result.map_err(|error| {
        if matches!(&error, WorkerError::Protocol(_)) {
            error
        } else {
            peer_check("feedback.context_error")
        }
    })
}

fn validate_feedback_inner(
    lease: &Lease,
    envelope: Option<Value>,
    plan_context: Option<&Value>,
    feedback_context: Option<&ReviewContext>,
) -> Result<WorkflowFeedbackContext, WorkerError> {
    let expected = lease
        .workflow_feedback_sha256
        .as_deref()
        .filter(|digest| forge_work::validation::is_digest(&json!(digest)))
        .ok_or_else(|| peer_check("feedback.envelope"))?;
    let review_id = lease
        .workflow_feedback_review_id
        .as_deref()
        .filter(|id| crate::candidate_source::is_canonical_uuid_str(id))
        .ok_or_else(|| peer_check("feedback.envelope"))?;
    let envelope = envelope.ok_or_else(|| peer_check("feedback.envelope"))?;
    let object = envelope
        .as_object()
        .filter(|object| {
            (object.len() == 4 || object.len() == 5)
                && [
                    "target_json",
                    "target_sha256",
                    "verdict_json",
                    "verdict_sha256",
                ]
                .iter()
                .all(|key| object.contains_key(*key))
                && object.keys().all(|key| {
                    [
                        "target_json",
                        "target_sha256",
                        "verdict_json",
                        "verdict_sha256",
                        "author_handoff",
                    ]
                    .contains(&key.as_str())
                })
        })
        .ok_or_else(|| peer_check("feedback.envelope"))?;
    if lease.workflow_review_id.is_some()
        || object["verdict_sha256"].as_str() != Some(expected)
        || !object["verdict_json"].is_string()
    {
        return Err(peer_check("feedback.envelope"));
    }
    let target = parse_review_target(
        object["target_json"]
            .as_str()
            .unwrap_or_default()
            .as_bytes(),
        object["target_sha256"].as_str().unwrap_or_default(),
    )
    .map_err(|error| peer_check(error.check.as_deref().unwrap_or("target.parse_error")))?;
    let verdict_json = object["verdict_json"].as_str().unwrap_or_default();
    if forge_work::canonical::sha256_hex(verdict_json.as_bytes()) != expected {
        return Err(peer_check("feedback.verdict_sha256"));
    }
    let verdict = parse_review_verdict(verdict_json.as_bytes(), &target)
        .map_err(|error| peer_check(error.check.as_deref().unwrap_or("verdict.parse_error")))?;
    let mut handoff: Option<AuthorHandoffContext> = None;
    let mut handoff_raw: Option<Value> = None;
    if let Some(handoff_value) = object.get("author_handoff") {
        let parsed = parse_author_handoff(
            handoff_value,
            &lease_as_value(lease),
            target["author_profile"].as_str().unwrap_or_default(),
            "peer",
        )
        .map_err(|_| peer_check("feedback.context_error"))?;
        let target_profile = match &parsed {
            AuthorHandoffContext::Peer(peer) => peer.base.target_author_profile.clone(),
            AuthorHandoffContext::Build(_) => String::new(),
        };
        if target["author_profile"].as_str() == Some(lease.agent_profile.as_str())
            || target_profile == target["reviewer_profile"].as_str().unwrap_or_default()
        {
            return Err(peer_check("feedback.author_handoff"));
        }
        handoff = Some(parsed);
        handoff_raw = Some(handoff_value.clone());
    }
    let plan_context = plan_context
        .filter(|context| context.is_object())
        .ok_or_else(|| peer_check("feedback.binding"))?;
    if target["workflow_id"].as_str() != lease.workflow_id.as_deref()
        || target["workflow_review_id"].as_str() != Some(review_id)
        || (target["author_profile"].as_str() != Some(lease.agent_profile.as_str())
            && handoff.is_none())
        || (target["source_task_id"].as_str() != Some(lease.task_id.as_str())
            && target["source_task_id"].as_str() != lease.parent_task_id.as_deref())
    {
        return Err(peer_check("feedback.binding"));
    }
    if target["target_kind"].as_str() == Some("plan") {
        if target["source_attempt_id"] != plan_context["plan_attempt_id"]
            || target["source_result_sha256"] != plan_context["plan_sha256"]
            || (target["base_revision"].as_str() != Some(lease.base_revision.as_str())
                && !linked_candidate_input(lease, None))
            || !matches!(
                (
                    lease.mode.as_str(),
                    verdict["decision"].as_str().unwrap_or_default()
                ),
                ("plan", "revise") | ("implement", "approve")
            )
        {
            return Err(peer_check("feedback.plan_binding"));
        }
    } else {
        let context = feedback_context
            .filter(|context| context.feedback_id.is_some())
            .ok_or_else(|| peer_check("feedback.code_binding"))?;
        if lease.mode != "implement" || verdict["decision"].as_str() != Some("revise") {
            return Err(peer_check("feedback.code_binding"));
        }
        let previous: Value = serde_json::from_slice(&context.content)
            .map_err(|_| peer_check("feedback.context_error"))?;
        let repair_mismatch = lease.parent_task_id.is_some()
            && target["source_task_id"].as_str() == lease.parent_task_id.as_deref()
            && target["review_id"].as_str() != lease.repair_source_review_id.as_deref();
        if previous["parent_attempt_id"] != target["source_attempt_id"]
            || previous["parent_result_sha256"] != target["source_result_sha256"]
            || previous["candidate_commit"] != target["candidate_commit"]
            || previous["gate_manifest_sha256"] != target["gate_manifest_sha256"]
            || repair_mismatch
            || target["approved_plan"]["attempt_id"] != plan_context["plan_attempt_id"]
            || target["approved_plan"]["sha256"] != plan_context["plan_sha256"]
        {
            return Err(peer_check("feedback.code_binding"));
        }
    }
    Ok(WorkflowFeedbackContext {
        content: verdict_json.as_bytes().to_vec(),
        sha256: expected.to_string(),
        workflow_id: target["workflow_id"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        workflow_review_id: review_id.to_string(),
        target_kind: target["target_kind"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        author_handoff: handoff_raw,
    })
}
