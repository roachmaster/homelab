//! Post-mortem Item 4: clear authorized takeover path when automation stops.
//!
//! Enforces three structural invariants:
//! 1. Only the Owner may execute a direct takeover (Coordinator may only resume;
//!    external agents like Muse have zero database/workflow mutation authority).
//! 2. Once an owner takeover is recorded (`TakenOverClosed`, `automation_frozen = true`),
//!    any subsequent resume or second takeover against that checkpoint is refused so
//!    automation can never double-apply.
//! 3. While waiting on a stopped checkpoint, Muse keeps its heartbeat up, skips any
//!    work depending on the stopped work, and reports the stall once (not repeatedly).

use crate::ast_graph::sha256_hex;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse};
use crate::pre_ci_gate::resolve_under_repo;
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeoverActorRole {
    Owner,
    Coordinator,
    ExternalAgent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeoverTrigger {
    StoppedAtCheckpointWithVerifiedWork,
    EscalatedWithVerifiedWork,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeoverRoute {
    Takeover,
    Resume,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowStateAfter {
    TakenOverClosed,
    ResumedPending,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeoverRequest {
    pub version: u32,
    pub workflow_id: String,
    pub actor_id: String,
    pub actor_role: TakeoverActorRole,
    pub recorded_at: String,
    pub trigger: TakeoverTrigger,
    pub route: TakeoverRoute,
    pub checkpoint_ref: String,
    pub verified_commit: String,
    pub verified_tree: String,
    pub release_record_ref: Option<String>,
    pub superseded_task_ids: Vec<String>,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeoverRecord {
    pub version: u32,
    pub workflow_id: String,
    pub actor_id: String,
    pub actor_role: TakeoverActorRole,
    pub recorded_at: String,
    pub trigger: TakeoverTrigger,
    pub route: TakeoverRoute,
    pub checkpoint_ref: String,
    pub verified_commit: String,
    pub verified_tree: String,
    pub release_record_ref: Option<String>,
    pub workflow_state_after: WorkflowStateAfter,
    pub automation_frozen: bool,
    pub superseded_task_ids: Vec<String>,
    pub reason: String,
    pub record_sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuseWaitInput {
    pub automation_stopped: bool,
    pub stall_already_reported: bool,
    pub candidate_depends_on_stopped_work: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MuseWaitAction {
    pub keep_heartbeat: bool,
    pub claim_work: bool,
    pub emit_stall_report: bool,
}

fn is_sha40(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn require_non_empty(value: &str, name: &str) -> Result<(), RepoToolError> {
    if value.trim().is_empty() {
        return Err(RepoToolError::Config(format!(
            "takeover field `{name}` must be non-empty"
        )));
    }
    Ok(())
}

/// Validate actor authority, existing workflow lock state, and build a hashed `TakeoverRecord`.
pub fn validate_and_build_takeover(
    req: &TakeoverRequest,
    existing: Option<&TakeoverRecord>,
) -> Result<TakeoverRecord, RepoToolError> {
    if req.version != 1 {
        return Err(RepoToolError::Config(format!(
            "unsupported takeover request version {}, expected 1",
            req.version
        )));
    }
    require_non_empty(&req.workflow_id, "workflow_id")?;
    require_non_empty(&req.actor_id, "actor_id")?;
    require_non_empty(&req.recorded_at, "recorded_at")?;
    require_non_empty(&req.checkpoint_ref, "checkpoint_ref")?;
    require_non_empty(&req.reason, "reason")?;

    if !is_sha40(&req.verified_commit) || !is_sha40(&req.verified_tree) {
        return Err(RepoToolError::Config(
            "verified_commit and verified_tree must be 40-char lowercase hex SHAs".into(),
        ));
    }

    match req.actor_role {
        TakeoverActorRole::ExternalAgent => {
            return Err(RepoToolError::Violation(
                "external agent cannot claim, waive, cancel, or take over workflow state".into(),
            ));
        }
        TakeoverActorRole::Coordinator if req.route == TakeoverRoute::Takeover => {
            return Err(RepoToolError::Violation(
                "only Owner may execute takeover; Coordinator may only authorize Resume".into(),
            ));
        }
        TakeoverActorRole::Owner | TakeoverActorRole::Coordinator => {}
    }

    if let Some(prev) = existing {
        if prev.workflow_state_after == WorkflowStateAfter::TakenOverClosed
            || prev.automation_frozen
        {
            return Err(RepoToolError::Violation(format!(
                "workflow {} already closed by takeover actor {:?} at {}; cannot resume or double-apply",
                prev.workflow_id, prev.actor_id, prev.recorded_at
            )));
        }
    }

    let (workflow_state_after, automation_frozen) = match req.route {
        TakeoverRoute::Takeover => (WorkflowStateAfter::TakenOverClosed, true),
        TakeoverRoute::Resume => (WorkflowStateAfter::ResumedPending, false),
    };

    let hash_payload = json!({
        "version": 1,
        "workflow_id": req.workflow_id.trim(),
        "actor_id": req.actor_id.trim(),
        "actor_role": req.actor_role,
        "recorded_at": req.recorded_at.trim(),
        "trigger": req.trigger,
        "route": req.route,
        "checkpoint_ref": req.checkpoint_ref.trim(),
        "verified_commit": req.verified_commit,
        "verified_tree": req.verified_tree,
        "release_record_ref": req.release_record_ref,
        "workflow_state_after": workflow_state_after,
        "automation_frozen": automation_frozen,
        "superseded_task_ids": req.superseded_task_ids,
        "reason": req.reason.trim(),
    });
    let canonical_bytes = serde_json::to_vec(&hash_payload)
        .map_err(|e| RepoToolError::Io(format!("serialize takeover digest input: {e}")))?;
    let record_sha256 = sha256_hex(&canonical_bytes);

    Ok(TakeoverRecord {
        version: 1,
        workflow_id: req.workflow_id.trim().to_string(),
        actor_id: req.actor_id.trim().to_string(),
        actor_role: req.actor_role,
        recorded_at: req.recorded_at.trim().to_string(),
        trigger: req.trigger,
        route: req.route,
        checkpoint_ref: req.checkpoint_ref.trim().to_string(),
        verified_commit: req.verified_commit.clone(),
        verified_tree: req.verified_tree.clone(),
        release_record_ref: req.release_record_ref.clone(),
        workflow_state_after,
        automation_frozen,
        superseded_task_ids: req.superseded_task_ids.clone(),
        reason: req.reason.trim().to_string(),
        record_sha256,
    })
}

/// Determine Muse behavior while waiting on an automation stall.
pub fn evaluate_muse_wait_action(input: MuseWaitInput) -> MuseWaitAction {
    if !input.automation_stopped {
        return MuseWaitAction {
            keep_heartbeat: true,
            claim_work: true,
            emit_stall_report: false,
        };
    }
    MuseWaitAction {
        keep_heartbeat: true,
        claim_work: !input.candidate_depends_on_stopped_work,
        emit_stall_report: !input.stall_already_reported,
    }
}

/// Record a validated takeover or resume decision directly inside a checkpoint JSON file.
pub fn record_takeover_in_checkpoint<F>(
    fs: &F,
    repo_root: &Path,
    checkpoint_path: &Path,
    req: &TakeoverRequest,
) -> Result<TakeoverRecord, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let resolved_cp = resolve_under_repo(repo_root, checkpoint_path);
    let raw = match fs.execute(RepoFsRequest::ReadBytes(resolved_cp.clone()))? {
        RepoFsResponse::Bytes(bytes) => bytes,
        _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    };
    let mut doc: Map<String, Value> = serde_json::from_slice(&raw).map_err(|e| {
        RepoToolError::Config(format!(
            "invalid checkpoint JSON object {}: {e}",
            resolved_cp.display()
        ))
    })?;
    let existing: Option<TakeoverRecord> = match doc.get("takeover") {
        None | Some(Value::Null) => None,
        Some(val) => Some(serde_json::from_value(val.clone()).map_err(|e| {
            RepoToolError::Config(format!(
                "corrupt existing takeover record in {}: {e}",
                resolved_cp.display()
            ))
        })?),
    };

    let record = validate_and_build_takeover(req, existing.as_ref())?;
    let record_val = serde_json::to_value(&record)
        .map_err(|e| RepoToolError::Io(format!("encode takeover record: {e}")))?;
    doc.insert("takeover".into(), record_val);

    let mut out = serde_json::to_vec_pretty(&Value::Object(doc))
        .map_err(|e| RepoToolError::Io(format!("encode updated checkpoint: {e}")))?;
    out.push(b'\n');
    fs.execute(RepoFsRequest::WriteBytes {
        path: resolved_cp,
        bytes: out,
    })?;
    Ok(record)
}

#[cfg(test)]
#[path = "takeover_test.rs"]
mod tests;
