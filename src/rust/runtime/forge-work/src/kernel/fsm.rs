//! Pure, deterministic FSM transition evaluation for `forge_kernel.{orchestrations,sub_events}`.

use super::types::{
    validate_identifier, KernelError, LifecycleKind, OrchestrationHead, OrchestrationStatus,
    SubEventPayload, SubEventRecord, UsageMetrics, VisibilityBoundary, MAX_OVERVIEW_BYTES,
};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

/// Command creating a new orchestration (`version = 1`, `last_seq = 1`) and its `Starting` event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartOrchestrationCommand {
    pub correlation_id: Uuid,
    pub parent_correlation_id: Option<Uuid>,
    pub sub_event_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub lifecycle_kind: LifecycleKind,
    pub visibility_boundary: VisibilityBoundary,
    pub initial_stage: String,
    pub initial_queue: Option<String>,
    pub policy_digest: Option<String>,
    pub overview: Value,
    pub node_name: String,
    pub actor_id: String,
    pub idempotency_key: String,
    pub causation_ids: Vec<Uuid>,
    pub artifact_sha256: Option<String>,
    pub title: String,
    pub base_revision: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

/// Typed state-transition actions applied to an existing `OrchestrationHead`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionAction {
    EnqueueStage {
        stage: String,
        queue: String,
        reason: Option<String>,
    },
    AcquireLease {
        stage: String,
        queue: String,
        holder: String,
        lease_token: Uuid,
        lease_ttl_secs: u64,
    },
    RecordCheckpoint {
        lease_token: Uuid,
        step_index: u32,
        summary: String,
        overview_patch: Option<Value>,
    },
    RecordReviewVerdict {
        lease_token: Uuid,
        approved: bool,
        findings_count: u32,
        next_stage: String,
        next_queue: Option<String>,
        summary: String,
    },
    BlockStage {
        lease_token: Option<Uuid>,
        blocker_code: String,
        detail: String,
    },
    RecordStageOneEvidence {
        stage: String,
        locator: String,
        evidence_rule: String,
        suite: String,
        execution_profile: String,
        policy_version: String,
        candidate_tree_sha: String,
    },
    CompleteSucceeded {
        lease_token: Option<Uuid>,
        final_stage: String,
        result_revision: Option<String>,
        summary: String,
        usage: Option<UsageMetrics>,
    },
    CompleteFailed {
        lease_token: Option<Uuid>,
        final_stage: String,
        error_code: String,
        detail: String,
        usage: Option<UsageMetrics>,
    },
    Cancel {
        reason: String,
    },
    Escalate {
        cause_code: String,
        reason: String,
    },
}

/// Command appending one `Stage` or `Terminal` sub-event and advancing `OrchestrationHead`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitionCommand {
    pub sub_event_id: Uuid,
    pub node_name: String,
    pub actor_id: String,
    pub idempotency_key: String,
    pub causation_ids: Vec<Uuid>,
    pub artifact_sha256: Option<String>,
    pub action: TransitionAction,
}

fn validate_stage_name(field: &str, val: &str) -> Result<(), KernelError> {
    if val.is_empty() || val.len() > 64 {
        return Err(KernelError::Validation(format!(
            "{field} must be 1..=64 characters"
        )));
    }
    let first = val.as_bytes()[0];
    if !first.is_ascii_lowercase()
        || !val.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-')
        })
    {
        return Err(KernelError::Validation(format!(
            "{field} `{val}` must match ^[a-z][a-z0-9_.-]{{0,63}}$"
        )));
    }
    Ok(())
}

fn validate_hex64(field: &str, raw: &str) -> Result<(), KernelError> {
    if raw.len() != 64
        || !raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(KernelError::Validation(format!(
            "{field} `{raw}` must be a 64-character lowercase hex digest"
        )));
    }
    Ok(())
}

fn validate_overview(overview: &Value) -> Result<(), KernelError> {
    if !overview.is_object() || overview.to_string().len() > MAX_OVERVIEW_BYTES {
        return Err(KernelError::Validation(format!(
            "overview must be a JSON object <= {MAX_OVERVIEW_BYTES} bytes"
        )));
    }
    Ok(())
}

fn validate_optional_non_blank(field: &str, val: &Option<String>) -> Result<(), KernelError> {
    if let Some(s) = val {
        if s.trim().is_empty() {
            return Err(KernelError::Validation(format!(
                "{field} must not be blank when present"
            )));
        }
    }
    Ok(())
}

fn validate_payload(payload: &SubEventPayload) -> Result<(), KernelError> {
    payload.validate()
}

fn verify_active_lease(head: &OrchestrationHead, expected: Uuid) -> Result<(), KernelError> {
    if head.status != OrchestrationStatus::Leased || head.lease_token != Some(expected) {
        return Err(KernelError::Conflict(format!(
            "orchestration `{}` lease token mismatch or stage is not leased",
            head.correlation_id
        )));
    }
    Ok(())
}

/// Evaluate initial orchestration creation into `(OrchestrationHead, SubEventRecord)` (`seq = 1`).
pub fn evaluate_start(
    cmd: &StartOrchestrationCommand,
    now_unix_ms: i64,
) -> Result<(OrchestrationHead, SubEventRecord), KernelError> {
    if cmd.owner_id.trim().is_empty() || cmd.owner_id.len() > 128 {
        return Err(KernelError::Validation(
            "owner_id must be 1..=128 non-blank bytes".into(),
        ));
    }
    if cmd.actor_id.trim().is_empty() || cmd.actor_id.len() > 128 {
        return Err(KernelError::Validation(
            "actor_id must be 1..=128 non-blank bytes".into(),
        ));
    }
    if cmd.title.trim().is_empty() || cmd.title.len() > 256 {
        return Err(KernelError::Validation(
            "title must be 1..=256 non-blank bytes".into(),
        ));
    }
    validate_identifier("project_alias", &cmd.project_alias, 64)?;
    validate_stage_name("initial_stage", &cmd.initial_stage)?;
    validate_identifier("node_name", &cmd.node_name, 96)?;
    validate_identifier("idempotency_key", &cmd.idempotency_key, 128)?;
    if let Some(q) = &cmd.initial_queue {
        validate_identifier("initial_queue", q, 96)?;
    }
    if let Some(digest) = &cmd.policy_digest {
        validate_hex64("policy_digest", digest)?;
    }
    if let Some(art) = &cmd.artifact_sha256 {
        validate_hex64("artifact_sha256", art)?;
    }
    validate_optional_non_blank("base_revision", &cmd.base_revision)?;
    validate_overview(&cmd.overview)?;

    let status = if cmd.initial_queue.is_some() {
        OrchestrationStatus::Queued
    } else {
        OrchestrationStatus::Blocked
    };
    let payload = SubEventPayload::LifecycleStarted {
        title: cmd.title.clone(),
        base_revision: cmd.base_revision.clone(),
        initial_queue: cmd.initial_queue.clone(),
        metadata: cmd.metadata.clone(),
    };
    validate_payload(&payload)?;

    let head = OrchestrationHead {
        correlation_id: cmd.correlation_id,
        parent_correlation_id: cmd.parent_correlation_id,
        owner_id: cmd.owner_id.clone(),
        project_alias: cmd.project_alias.clone(),
        lifecycle_kind: cmd.lifecycle_kind,
        visibility_boundary: cmd.visibility_boundary,
        current_stage: cmd.initial_stage.clone(),
        status,
        assigned_queue: cmd.initial_queue.clone(),
        lease_holder: None,
        lease_token: None,
        lease_expires_at_ms: None,
        version: 1,
        last_seq: 1,
        policy_digest: cmd.policy_digest.clone(),
        overview: cmd.overview.clone(),
        created_at_ms: now_unix_ms,
        updated_at_ms: now_unix_ms,
        completed_at_ms: None,
    };
    let event = SubEventRecord {
        correlation_id: cmd.correlation_id,
        seq: 1,
        sub_event_id: cmd.sub_event_id,
        node_role: payload.node_role(),
        node_kind: payload.node_kind().to_string(),
        node_name: cmd.node_name.clone(),
        actor_id: cmd.actor_id.clone(),
        idempotency_key: cmd.idempotency_key.clone(),
        causation_ids: cmd.causation_ids.clone(),
        artifact_sha256: cmd.artifact_sha256.clone(),
        payload,
        created_at_ms: now_unix_ms,
    };
    Ok((head, event))
}

/// Evaluate one FSM state transition on `head`, returning updated head (`version + 1`) and event.
pub fn evaluate_transition(
    head: &OrchestrationHead,
    cmd: &TransitionCommand,
    now_unix_ms: i64,
) -> Result<(OrchestrationHead, SubEventRecord), KernelError> {
    let is_revival = matches!(cmd.action, TransitionAction::EnqueueStage { .. })
        && matches!(
            head.status,
            OrchestrationStatus::Failed
                | OrchestrationStatus::Cancelled
                | OrchestrationStatus::Escalated
        );
    if head.status.is_terminal() && !is_revival {
        return Err(KernelError::Conflict(format!(
            "orchestration `{}` is already in terminal status `{}`",
            head.correlation_id,
            head.status.as_str()
        )));
    }
    if cmd.actor_id.trim().is_empty() || cmd.actor_id.len() > 128 {
        return Err(KernelError::Validation(
            "actor_id must be 1..=128 non-blank bytes".into(),
        ));
    }
    validate_identifier("node_name", &cmd.node_name, 96)?;
    validate_identifier("idempotency_key", &cmd.idempotency_key, 128)?;
    if let Some(art) = &cmd.artifact_sha256 {
        validate_hex64("artifact_sha256", art)?;
    }

    let mut next = head.clone();
    next.version += 1;
    next.last_seq += 1;
    next.updated_at_ms = now_unix_ms;

    let payload = match &cmd.action {
        TransitionAction::EnqueueStage {
            stage,
            queue,
            reason,
        } => {
            validate_stage_name("stage", stage)?;
            validate_identifier("queue", queue, 96)?;
            validate_optional_non_blank("reason", reason)?;
            next.current_stage = stage.clone();
            next.status = OrchestrationStatus::Queued;
            next.assigned_queue = Some(queue.clone());
            next.lease_holder = None;
            next.lease_token = None;
            next.lease_expires_at_ms = None;
            next.completed_at_ms = None;
            SubEventPayload::StageQueued {
                stage: stage.clone(),
                queue: queue.clone(),
                reason: reason.clone(),
            }
        }
        TransitionAction::AcquireLease {
            stage,
            queue,
            holder,
            lease_token,
            lease_ttl_secs,
        } => {
            validate_stage_name("stage", stage)?;
            validate_identifier("queue", queue, 96)?;
            if holder.trim().is_empty() || holder.len() > 128 {
                return Err(KernelError::Validation(
                    "lease holder must be 1..=128 non-blank bytes".into(),
                ));
            }
            if !(1..=86_400).contains(lease_ttl_secs) {
                return Err(KernelError::Validation(
                    "lease_ttl_secs must be between 1 and 86400 seconds".into(),
                ));
            }
            let claimable = match head.status {
                OrchestrationStatus::Queued => head.assigned_queue.as_deref() == Some(queue),
                OrchestrationStatus::Leased => {
                    head.assigned_queue.as_deref() == Some(queue)
                        && head
                            .lease_expires_at_ms
                            .is_some_and(|exp| exp <= now_unix_ms)
                }
                _ => false,
            };
            if !claimable {
                return Err(KernelError::Conflict(format!(
                    "orchestration `{}` is not claimable on queue `{queue}`",
                    head.correlation_id
                )));
            }
            let ttl_ms = i64::try_from(*lease_ttl_secs)
                .map_err(|_| KernelError::Validation("lease ttl overflow".into()))?
                .saturating_mul(1000);
            next.current_stage = stage.clone();
            next.status = OrchestrationStatus::Leased;
            next.assigned_queue = Some(queue.clone());
            next.lease_holder = Some(holder.clone());
            next.lease_token = Some(*lease_token);
            next.lease_expires_at_ms = Some(now_unix_ms.saturating_add(ttl_ms));
            SubEventPayload::StageLeased {
                stage: stage.clone(),
                queue: queue.clone(),
                holder: holder.clone(),
                lease_token: *lease_token,
                lease_ttl_secs: *lease_ttl_secs,
            }
        }
        TransitionAction::RecordCheckpoint {
            lease_token,
            step_index,
            summary,
            overview_patch,
        } => {
            verify_active_lease(head, *lease_token)?;
            if summary.trim().is_empty() {
                return Err(KernelError::Validation("summary must not be empty".into()));
            }
            if let Some(patch) = overview_patch {
                let patch_obj = patch.as_object().ok_or_else(|| {
                    KernelError::Validation("overview_patch must be a JSON object".into())
                })?;
                if let Some(cur) = next.overview.as_object_mut() {
                    for (k, v) in patch_obj {
                        cur.insert(k.clone(), v.clone());
                    }
                }
                validate_overview(&next.overview)?;
            }
            SubEventPayload::StageCheckpoint {
                stage: head.current_stage.clone(),
                lease_token: *lease_token,
                step_index: *step_index,
                summary: summary.clone(),
            }
        }
        TransitionAction::RecordReviewVerdict {
            lease_token,
            approved,
            findings_count,
            next_stage,
            next_queue,
            summary,
        } => {
            verify_active_lease(head, *lease_token)?;
            validate_stage_name("next_stage", next_stage)?;
            if summary.trim().is_empty() {
                return Err(KernelError::Validation("summary must not be empty".into()));
            }
            if let Some(q) = next_queue {
                validate_identifier("next_queue", q, 96)?;
                next.status = OrchestrationStatus::Queued;
                next.assigned_queue = Some(q.clone());
            } else {
                next.status = OrchestrationStatus::Blocked;
                next.assigned_queue = None;
            }
            next.current_stage = next_stage.clone();
            next.lease_holder = None;
            next.lease_token = None;
            next.lease_expires_at_ms = None;
            SubEventPayload::ReviewVerdict {
                stage: head.current_stage.clone(),
                lease_token: *lease_token,
                approved: *approved,
                findings_count: *findings_count,
                next_queue: next_queue.clone(),
                summary: summary.clone(),
            }
        }
        TransitionAction::BlockStage {
            lease_token,
            blocker_code,
            detail,
        } => {
            if let Some(tok) = lease_token {
                verify_active_lease(head, *tok)?;
            }
            validate_identifier("blocker_code", blocker_code, 64)?;
            if detail.trim().is_empty() {
                return Err(KernelError::Validation("detail must not be empty".into()));
            }
            next.status = OrchestrationStatus::Blocked;
            next.assigned_queue = None;
            next.lease_holder = None;
            next.lease_token = None;
            next.lease_expires_at_ms = None;
            SubEventPayload::StageBlocked {
                stage: head.current_stage.clone(),
                blocker_code: blocker_code.clone(),
                detail: detail.clone(),
            }
        }
        TransitionAction::RecordStageOneEvidence {
            stage,
            locator,
            evidence_rule,
            suite,
            execution_profile,
            policy_version,
            candidate_tree_sha,
        } => {
            if cmd.artifact_sha256.is_none() {
                return Err(KernelError::Validation(
                    "Stage-1 evidence transition requires artifact_sha256".into(),
                ));
            }
            super::stage1_evidence::validate_stage1_fields(
                stage,
                locator,
                evidence_rule,
                suite,
                execution_profile,
                policy_version,
                candidate_tree_sha,
            )?;
            SubEventPayload::StageOneEvidence {
                stage: stage.clone(),
                locator: locator.clone(),
                evidence_rule: evidence_rule.clone(),
                suite: suite.clone(),
                execution_profile: execution_profile.clone(),
                policy_version: policy_version.clone(),
                candidate_tree_sha: candidate_tree_sha.clone(),
            }
        }
        TransitionAction::CompleteSucceeded {
            lease_token,
            final_stage,
            result_revision,
            summary,
            usage,
        } => {
            if let Some(tok) = lease_token {
                verify_active_lease(head, *tok)?;
            }
            validate_stage_name("final_stage", final_stage)?;
            validate_optional_non_blank("result_revision", result_revision)?;
            if summary.trim().is_empty() {
                return Err(KernelError::Validation("summary must not be empty".into()));
            }
            if let Some(metrics) = usage {
                metrics.validate()?;
            }
            finish_terminal(
                &mut next,
                final_stage,
                OrchestrationStatus::Succeeded,
                now_unix_ms,
            );
            SubEventPayload::LifecycleSucceeded {
                final_stage: final_stage.clone(),
                result_revision: result_revision.clone(),
                summary: summary.clone(),
                usage: usage.clone(),
            }
        }
        TransitionAction::CompleteFailed {
            lease_token,
            final_stage,
            error_code,
            detail,
            usage,
        } => {
            if let Some(tok) = lease_token {
                verify_active_lease(head, *tok)?;
            }
            validate_stage_name("final_stage", final_stage)?;
            validate_identifier("error_code", error_code, 64)?;
            if detail.trim().is_empty() {
                return Err(KernelError::Validation("detail must not be empty".into()));
            }
            if let Some(metrics) = usage {
                metrics.validate()?;
            }
            finish_terminal(
                &mut next,
                final_stage,
                OrchestrationStatus::Failed,
                now_unix_ms,
            );
            SubEventPayload::LifecycleFailed {
                final_stage: final_stage.clone(),
                error_code: error_code.clone(),
                detail: detail.clone(),
                usage: usage.clone(),
            }
        }
        TransitionAction::Cancel { reason } => {
            if reason.trim().is_empty() {
                return Err(KernelError::Validation("reason must not be empty".into()));
            }
            let final_stage = head.current_stage.clone();
            finish_terminal(
                &mut next,
                &final_stage,
                OrchestrationStatus::Cancelled,
                now_unix_ms,
            );
            SubEventPayload::LifecycleCancelled {
                final_stage,
                reason: reason.clone(),
            }
        }
        TransitionAction::Escalate { cause_code, reason } => {
            validate_identifier("cause_code", cause_code, 64)?;
            if reason.trim().is_empty() {
                return Err(KernelError::Validation("reason must not be empty".into()));
            }
            let final_stage = head.current_stage.clone();
            finish_terminal(
                &mut next,
                &final_stage,
                OrchestrationStatus::Escalated,
                now_unix_ms,
            );
            SubEventPayload::LifecycleEscalated {
                final_stage,
                cause_code: cause_code.clone(),
                reason: reason.clone(),
            }
        }
    };

    validate_payload(&payload)?;
    let event = SubEventRecord {
        correlation_id: head.correlation_id,
        seq: next.last_seq,
        sub_event_id: cmd.sub_event_id,
        node_role: payload.node_role(),
        node_kind: payload.node_kind().to_string(),
        node_name: cmd.node_name.clone(),
        actor_id: cmd.actor_id.clone(),
        idempotency_key: cmd.idempotency_key.clone(),
        causation_ids: cmd.causation_ids.clone(),
        artifact_sha256: cmd.artifact_sha256.clone(),
        payload,
        created_at_ms: now_unix_ms,
    };
    Ok((next, event))
}

fn finish_terminal(
    next: &mut OrchestrationHead,
    final_stage: &str,
    status: OrchestrationStatus,
    now_unix_ms: i64,
) {
    next.current_stage = final_stage.to_string();
    next.status = status;
    next.assigned_queue = None;
    next.lease_holder = None;
    next.lease_token = None;
    next.lease_expires_at_ms = None;
    next.completed_at_ms = Some(now_unix_ms);
}
