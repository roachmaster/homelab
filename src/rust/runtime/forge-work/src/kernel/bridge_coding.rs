//! Pure domain mappers from coding task lifecycles onto FSM kernel commands and wakeups.

use super::fsm::{StartOrchestrationCommand, TransitionAction, TransitionCommand};
use super::port::ClaimSpec;
use super::types::{
    ArtifactBlob, KernelError, LifecycleKind, OutboxWakeup, UsageMetrics, VisibilityBoundary,
};
use crate::event_delivery::{DeliveryEvent, DeliveryKind, DELIVERY_SCHEMA_VERSION};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const DEFAULT_CODING_LEASE_TTL_SECS: u64 = 60;

/// Canonical worker queue identifier for a coding `agent_profile`.
pub fn coding_queue_name(agent_profile: &str) -> String {
    format!("coding.{agent_profile}")
}

/// Sanitize a mode or stage label so it always satisfies `^[a-z][a-z0-9_.-]{0,63}$`.
pub fn normalize_stage_name(raw: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() || matches!(lower, '_' | '.' | '-')
        {
            out.push(lower);
        } else if ch.is_whitespace() || ch == '/' || ch == ':' {
            out.push('_');
        }
        if out.len() == 64 {
            break;
        }
    }
    if out.is_empty() || !out.as_bytes()[0].is_ascii_lowercase() {
        fallback.to_string()
    } else {
        out
    }
}

/// Sanitize an arbitrary client idempotency key or label to a safe kernel identifier
/// without truncating or collapsing distinct long/punctuated keys.
pub fn normalize_kernel_key(prefix: &str, raw: &str) -> String {
    let mut clean_prefix = String::with_capacity(prefix.len().min(48));
    for byte in prefix.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b':' | b'/' | b'-') {
            clean_prefix.push(char::from(byte));
        } else {
            clean_prefix.push('_');
        }
        if clean_prefix.len() == 48 {
            break;
        }
    }
    while clean_prefix.ends_with(':') {
        clean_prefix.pop();
    }
    if clean_prefix.is_empty() {
        clean_prefix.push_str("idem");
    }

    let raw_safe = !raw.is_empty()
        && !raw.starts_with("sha256:")
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-'));
    if raw_safe && clean_prefix.len() + 1 + raw.len() <= 128 {
        return format!("{clean_prefix}:{raw}");
    }

    let mut material = Vec::with_capacity(prefix.len() + 1 + raw.len());
    material.extend_from_slice(prefix.as_bytes());
    material.push(0);
    material.extend_from_slice(raw.as_bytes());
    let digest = crate::canonical::sha256_hex(&material);
    format!("{clean_prefix}:sha256:{digest}")
}

/// Build a `FORGE_TASKS` wakeup sharing `event_id` as `Nats-Msg-Id`.
pub fn task_dispatch_wakeup(
    event_id: Uuid,
    task_id: Uuid,
    agent_profile: &str,
) -> Result<OutboxWakeup, KernelError> {
    let delivery = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id,
        kind: DeliveryKind::TaskDispatch {
            task_id,
            profile: agent_profile.to_string(),
        },
    };
    let bytes = delivery
        .to_payload()
        .map_err(|e| KernelError::Validation(e.to_string()))?;
    let payload: Value =
        serde_json::from_slice(&bytes).map_err(|e| KernelError::PayloadCodec(e.to_string()))?;
    let wakeup = OutboxWakeup {
        stream_name: delivery.stream().to_string(),
        subject: delivery.subject(),
        payload,
    };
    wakeup.validate()?;
    Ok(wakeup)
}

/// Input specification for starting a `CodingTask` orchestration (`seq = 1`).
#[derive(Clone, Debug)]
pub struct CodingStartSpec {
    pub task_id: Uuid,
    pub coding_event_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub title: String,
    pub base_revision: String,
    pub mode: String,
    pub agent_profile: String,
    pub task_kind: String,
    pub recipe_digest: String,
    pub policy_digest: Option<String>,
    pub prompt: String,
    pub acceptance_criteria: String,
    pub defect: Option<Value>,
    pub actor_id: String,
    pub idempotency_key: String,
    pub visibility_boundary: VisibilityBoundary,
}

/// Build `(StartOrchestrationCommand, Option<ArtifactBlob>, OutboxWakeup)` for task admission.
pub fn build_coding_start(
    spec: CodingStartSpec,
) -> Result<
    (
        StartOrchestrationCommand,
        Option<ArtifactBlob>,
        OutboxWakeup,
    ),
    KernelError,
> {
    let stage = normalize_stage_name(&spec.mode, "implement");
    let queue = coding_queue_name(&spec.agent_profile);
    let artifact_doc = json!({
        "prompt": spec.prompt,
        "acceptance_criteria": spec.acceptance_criteria,
        "task_kind": spec.task_kind,
        "defect": spec.defect,
        "recipe_digest": spec.recipe_digest,
    });
    let artifact_bytes =
        serde_json::to_vec(&artifact_doc).map_err(|e| KernelError::PayloadCodec(e.to_string()))?;
    let artifact = ArtifactBlob::from_bytes("application/json", artifact_bytes)?;

    let mut metadata = BTreeMap::new();
    metadata.insert("mode".into(), spec.mode.clone());
    metadata.insert("agent_profile".into(), spec.agent_profile.clone());
    metadata.insert("task_kind".into(), spec.task_kind.clone());
    metadata.insert("recipe_digest".into(), spec.recipe_digest.clone());

    let bounded_title: String = spec.title.chars().take(240).collect();
    let clean_title = if bounded_title.trim().is_empty() {
        "Coding task".to_string()
    } else {
        bounded_title
    };

    let overview = json!({
        "title": clean_title,
        "mode": spec.mode,
        "agent_profile": spec.agent_profile,
        "task_kind": spec.task_kind,
        "base_revision": spec.base_revision,
        "recipe_digest": spec.recipe_digest,
    });
    let wakeup = task_dispatch_wakeup(spec.coding_event_id, spec.task_id, &spec.agent_profile)?;
    let cmd = StartOrchestrationCommand {
        correlation_id: spec.task_id,
        parent_correlation_id: None,
        sub_event_id: spec.coding_event_id,
        owner_id: spec.owner_id,
        project_alias: spec.project_alias,
        lifecycle_kind: LifecycleKind::CodingTask,
        visibility_boundary: spec.visibility_boundary,
        initial_stage: stage,
        initial_queue: Some(queue),
        policy_digest: spec
            .policy_digest
            .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit())),
        overview,
        node_name: "coding.admitted".into(),
        actor_id: non_empty_actor(&spec.actor_id),
        idempotency_key: normalize_kernel_key("submit", &spec.idempotency_key),
        causation_ids: Vec::new(),
        artifact_sha256: Some(artifact.sha256.clone()),
        title: clean_title,
        base_revision: Some(spec.base_revision),
        metadata,
    };
    Ok((cmd, Some(artifact), wakeup))
}

/// Build `(TransitionCommand, OutboxWakeup)` when resuming or re-queueing a coding task.
pub fn build_coding_resume(
    task_id: Uuid,
    coding_event_id: Uuid,
    mode: &str,
    agent_profile: &str,
    actor_id: &str,
    idempotency_key: &str,
    note: Option<&str>,
) -> Result<(TransitionCommand, OutboxWakeup), KernelError> {
    let stage = normalize_stage_name(mode, "implement");
    let queue = coding_queue_name(agent_profile);
    let wakeup = task_dispatch_wakeup(coding_event_id, task_id, agent_profile)?;
    let reason = note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let cmd = TransitionCommand {
        sub_event_id: coding_event_id,
        node_name: "coding.resumed".into(),
        actor_id: non_empty_actor(actor_id),
        idempotency_key: normalize_kernel_key("resume", idempotency_key),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        action: TransitionAction::EnqueueStage {
            stage,
            queue,
            reason,
        },
    };
    Ok((cmd, wakeup))
}

/// Build deterministic `ClaimSpec` for a coding worker attempt lease.
pub fn build_coding_claim_spec(
    agent_profile: &str,
    worker_id: &str,
    attempt_id: Uuid,
    attempt_token: Uuid,
    lease_ttl_secs: u64,
    now_unix_ms: i64,
) -> ClaimSpec {
    ClaimSpec {
        queue: coding_queue_name(agent_profile),
        holder: non_empty_actor(worker_id),
        lease_token: attempt_token,
        sub_event_id: attempt_id,
        node_name: "coding.attempt_claimed".into(),
        idempotency_key: format!("claim:{attempt_id}"),
        lease_ttl_secs: lease_ttl_secs.clamp(1, 86_400),
        now_unix_ms,
    }
}

/// Build a `StageCheckpoint` transition for a leased coding attempt.
pub fn build_coding_checkpoint(
    sub_event_id: Uuid,
    worker_id: &str,
    attempt_token: Uuid,
    step_index: u32,
    summary: &str,
    idem_suffix: &str,
    overview_patch: Option<Value>,
) -> TransitionCommand {
    let clean_summary = non_empty_text(summary, "worker checkpoint");
    TransitionCommand {
        sub_event_id,
        node_name: "coding.checkpoint".into(),
        actor_id: non_empty_actor(worker_id),
        idempotency_key: normalize_kernel_key("ckpt", idem_suffix),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        action: TransitionAction::RecordCheckpoint {
            lease_token: attempt_token,
            step_index,
            summary: clean_summary,
            overview_patch,
        },
    }
}

/// Best-effort extraction of typed `UsageMetrics` from an untyped worker usage JSON blob.
pub fn extract_usage_metrics(raw: Option<&Value>) -> Option<UsageMetrics> {
    let obj = raw?.as_object()?;
    let input_tokens = obj
        .get("input_tokens")
        .or_else(|| obj.get("prompt_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = obj
        .get("output_tokens")
        .or_else(|| obj.get("completion_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let latency_ms = obj
        .get("latency_ms")
        .or_else(|| obj.get("duration_ms"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let model = obj
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string();
    Some(UsageMetrics {
        input_tokens,
        output_tokens,
        latency_ms,
        model,
    })
}

/// Input specification for recording a coding worker's `publish` outcome.
#[derive(Clone, Debug)]
pub struct CodingPublishSpec<'a> {
    pub sub_event_id: Uuid,
    pub attempt_id: Uuid,
    pub attempt_token: Uuid,
    pub worker_id: &'a str,
    pub mode: &'a str,
    pub review_required: bool,
    pub outcome: &'a str,
    pub summary: &'a str,
    pub failure_cause: Option<&'a str>,
    pub result_revision: Option<String>,
    pub manifest_json: Option<&'a Value>,
    pub usage_json: Option<&'a Value>,
}

/// Build `(TransitionCommand, Option<ArtifactBlob>)` when a worker publishes its attempt outcome.
pub fn build_coding_publish(
    spec: CodingPublishSpec<'_>,
) -> Result<(TransitionCommand, Option<ArtifactBlob>), KernelError> {
    let artifact = match spec.manifest_json {
        Some(manifest) => {
            let bytes = serde_json::to_vec(manifest)
                .map_err(|e| KernelError::PayloadCodec(e.to_string()))?;
            Some(ArtifactBlob::from_bytes("application/json", bytes)?)
        }
        None => None,
    };
    let artifact_sha256 = artifact.as_ref().map(|a| a.sha256.clone());
    let usage = extract_usage_metrics(spec.usage_json);
    let stage = normalize_stage_name(spec.mode, "implement");
    let clean_summary = non_empty_text(spec.summary, "attempt published");

    let (node_name, action) =
        if matches!(spec.outcome, "succeeded" | "completed" | "awaiting_review") {
            if spec.outcome == "awaiting_review" || spec.review_required {
                (
                    "coding.awaiting_review",
                    TransitionAction::BlockStage {
                        lease_token: Some(spec.attempt_token),
                        blocker_code: "awaiting_review".into(),
                        detail: clean_summary,
                    },
                )
            } else {
                (
                    "coding.completed",
                    TransitionAction::CompleteSucceeded {
                        lease_token: Some(spec.attempt_token),
                        final_stage: stage,
                        result_revision: spec.result_revision,
                        summary: clean_summary,
                        usage,
                    },
                )
            }
        } else if spec.outcome == "needs_reconcile" {
            (
                "coding.needs_reconcile",
                TransitionAction::BlockStage {
                    lease_token: Some(spec.attempt_token),
                    blocker_code: "needs_reconcile".into(),
                    detail: clean_summary,
                },
            )
        } else {
            let code = spec
                .failure_cause
                .map(|c| normalize_stage_name(c, "attempt_failed"))
                .unwrap_or_else(|| "attempt_failed".into());
            (
                "coding.failed",
                TransitionAction::CompleteFailed {
                    lease_token: Some(spec.attempt_token),
                    final_stage: stage,
                    error_code: code,
                    detail: clean_summary,
                    usage,
                },
            )
        };

    let cmd = TransitionCommand {
        sub_event_id: spec.sub_event_id,
        node_name: node_name.into(),
        actor_id: non_empty_actor(spec.worker_id),
        idempotency_key: format!("publish:{}", spec.attempt_id),
        causation_ids: vec![spec.attempt_id],
        artifact_sha256,
        action,
    };
    Ok((cmd, artifact))
}

/// Build a `StageBlocked` transition when a worker records an interrupted attempt stop.
pub fn build_coding_stop(
    sub_event_id: Uuid,
    attempt_id: Uuid,
    worker_id: &str,
    cause: &str,
    summary: &str,
) -> TransitionCommand {
    let blocker = normalize_stage_name(cause, "worker_stopped");
    TransitionCommand {
        sub_event_id,
        node_name: "coding.stopped".into(),
        actor_id: non_empty_actor(worker_id),
        idempotency_key: format!("stop:{attempt_id}"),
        causation_ids: vec![attempt_id],
        artifact_sha256: None,
        action: TransitionAction::BlockStage {
            lease_token: None,
            blocker_code: blocker,
            detail: non_empty_text(summary, "worker recorded stop"),
        },
    }
}

/// Build a terminal `CompleteSucceeded` transition for owner `accept`.
pub fn build_coding_accept(
    sub_event_id: Uuid,
    actor_id: &str,
    idempotency_key: &str,
    review_note: &str,
    result_revision: Option<String>,
) -> TransitionCommand {
    TransitionCommand {
        sub_event_id,
        node_name: "coding.accepted".into(),
        actor_id: non_empty_actor(actor_id),
        idempotency_key: normalize_kernel_key("accept", idempotency_key),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        action: TransitionAction::CompleteSucceeded {
            lease_token: None,
            final_stage: "accept".into(),
            result_revision,
            summary: non_empty_text(review_note, "accepted by owner"),
            usage: None,
        },
    }
}

/// Build a terminal `Cancel` transition for operator or policy cancellation.
pub fn build_coding_cancel(
    sub_event_id: Uuid,
    actor_id: &str,
    idempotency_key: &str,
    reason: &str,
) -> TransitionCommand {
    TransitionCommand {
        sub_event_id,
        node_name: "coding.cancelled".into(),
        actor_id: non_empty_actor(actor_id),
        idempotency_key: normalize_kernel_key("cancel", idempotency_key),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        action: TransitionAction::Cancel {
            reason: non_empty_text(reason, "cancelled"),
        },
    }
}

pub(crate) fn non_empty_actor(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "system".into()
    } else {
        trimmed.chars().take(128).collect()
    }
}

pub(crate) fn non_empty_text(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        fallback.into()
    } else {
        trimmed.to_string()
    }
}
