//! Pure domain mappers from peer-review & owner-verdict flows onto FSM kernel commands.

use super::bridge_coding::{
    coding_queue_name, non_empty_actor, non_empty_text, normalize_kernel_key, normalize_stage_name,
    task_dispatch_wakeup,
};
use super::fsm::{StartOrchestrationCommand, TransitionAction, TransitionCommand};
use super::port::ClaimSpec;
use super::types::{ArtifactBlob, KernelError, LifecycleKind, OutboxWakeup, VisibilityBoundary};
use crate::decision_requests::ReviewDecision;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

pub const REVIEW_QUEUE_NAME: &str = "review.verify";
pub const PUBLICATION_MERGE_QUEUE: &str = "publication.merge";
pub const DEFAULT_REVIEW_LEASE_TTL_SECS: u64 = 60;

/// Input specification for spawning a child `PeerReview` orchestration under `task_id`.
#[derive(Clone, Debug)]
pub struct ReviewStartSpec {
    pub review_id: Uuid,
    pub task_id: Uuid,
    pub sub_event_id: Uuid,
    pub owner_id: String,
    pub project_alias: String,
    pub phase: String,
    pub base_revision: Option<String>,
    pub attempt_id: Option<Uuid>,
    pub actor_id: String,
    pub visibility_boundary: VisibilityBoundary,
}

/// Build `StartOrchestrationCommand` for a child `PeerReview` orchestration (`seq = 1`).
pub fn build_review_start(spec: ReviewStartSpec) -> StartOrchestrationCommand {
    let stage = normalize_stage_name(&spec.phase, "local");
    let mut metadata = BTreeMap::new();
    metadata.insert("phase".into(), spec.phase.clone());
    metadata.insert("parent_task_id".into(), spec.task_id.to_string());
    if let Some(att) = spec.attempt_id {
        metadata.insert("attempt_id".into(), att.to_string());
    }
    let causation_ids = spec.attempt_id.into_iter().collect();
    let title = format!("Peer review ({})", spec.phase);
    StartOrchestrationCommand {
        correlation_id: spec.review_id,
        parent_correlation_id: Some(spec.task_id),
        sub_event_id: spec.sub_event_id,
        owner_id: spec.owner_id,
        project_alias: spec.project_alias,
        lifecycle_kind: LifecycleKind::PeerReview,
        visibility_boundary: spec.visibility_boundary,
        initial_stage: stage,
        initial_queue: Some(REVIEW_QUEUE_NAME.into()),
        policy_digest: None,
        overview: json!({
            "task_id": spec.task_id.to_string(),
            "phase": spec.phase,
            "attempt_id": spec.attempt_id.map(|u| u.to_string()),
        }),
        node_name: "review.queued".into(),
        actor_id: non_empty_actor(&spec.actor_id),
        idempotency_key: format!("review_start:{}", spec.review_id),
        causation_ids,
        artifact_sha256: None,
        title,
        base_revision: spec.base_revision,
        metadata,
    }
}

/// Build deterministic `ClaimSpec` when a review worker claims `review_id`.
pub fn build_review_claim_spec(
    worker_id: &str,
    lease_token: Uuid,
    lease_ttl_secs: u64,
    now_unix_ms: i64,
) -> ClaimSpec {
    ClaimSpec {
        queue: REVIEW_QUEUE_NAME.into(),
        holder: non_empty_actor(worker_id),
        lease_token,
        sub_event_id: Uuid::new_v5(&Uuid::NAMESPACE_OID, lease_token.as_bytes()),
        node_name: "review.claimed".into(),
        idempotency_key: format!("review_claim:{lease_token}"),
        lease_ttl_secs: lease_ttl_secs.clamp(1, 86_400),
        now_unix_ms,
    }
}

/// Input specification for recording `review_finish` on a leased `PeerReview` child orchestration.
#[derive(Clone, Debug)]
pub struct ReviewFinishSpec<'a> {
    pub review_id: Uuid,
    pub lease_token: Uuid,
    pub actor_id: &'a str,
    pub outcome: &'a Value,
    pub receipt_status: &'a str,
}

/// Build `(Vec<TransitionCommand>, Option<ArtifactBlob>)` for `review_finish`.
///
/// When `receipt_status == "waiting_hosted"`, re-queues the child `PeerReview` onto
/// `REVIEW_QUEUE_NAME` (`status = Queued`) for the next hosted check poll cycle instead of
/// closing the orchestration prematurely.
pub fn build_review_finish(
    spec: ReviewFinishSpec<'_>,
) -> Result<(Vec<TransitionCommand>, Option<ArtifactBlob>), KernelError> {
    let findings = spec.outcome.get("findings").cloned().unwrap_or(json!([]));
    let findings_count = findings
        .as_array()
        .and_then(|a| u32::try_from(a.len()).ok())
        .unwrap_or(0);
    let artifact = if findings_count > 0 {
        let bytes =
            serde_json::to_vec(&findings).map_err(|e| KernelError::PayloadCodec(e.to_string()))?;
        Some(ArtifactBlob::from_bytes("application/json", bytes)?)
    } else {
        None
    };
    let artifact_sha256 = artifact.as_ref().map(|a| a.sha256.clone());

    let disposition = spec
        .outcome
        .get("disposition")
        .and_then(Value::as_str)
        .unwrap_or(spec.receipt_status);
    let raw_summary = spec
        .outcome
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or(spec.receipt_status);
    let summary = non_empty_text(raw_summary, "review finished");
    let candidate_commit = spec
        .outcome
        .get("candidate_commit")
        .and_then(Value::as_str)
        .map(str::to_string);

    let waiting_hosted = spec.receipt_status == "waiting_hosted";
    let approved = matches!(
        spec.receipt_status,
        "hosted_green" | "approved" | "awaiting_review"
    ) && findings_count == 0;

    let verdict_event_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("verdict:{}:{}", spec.review_id, spec.lease_token).as_bytes(),
    );
    let verdict_cmd = TransitionCommand {
        sub_event_id: verdict_event_id,
        node_name: "review.verdict".into(),
        actor_id: non_empty_actor(spec.actor_id),
        idempotency_key: format!("review_verdict:{}", spec.lease_token),
        causation_ids: Vec::new(),
        artifact_sha256,
        action: TransitionAction::RecordReviewVerdict {
            lease_token: spec.lease_token,
            approved,
            findings_count,
            next_stage: if waiting_hosted {
                "hosted".into()
            } else {
                "decided".into()
            },
            next_queue: if waiting_hosted {
                Some(REVIEW_QUEUE_NAME.into())
            } else {
                None
            },
            summary: summary.clone(),
        },
    };

    let mut commands = vec![verdict_cmd];
    if !waiting_hosted {
        let term_event_id = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("review_done:{}:{}", spec.review_id, spec.lease_token).as_bytes(),
        );
        let term_action = match spec.receipt_status {
            "cancelled" => TransitionAction::Cancel {
                reason: summary.clone(),
            },
            "handoff" => TransitionAction::Escalate {
                cause_code: normalize_stage_name(disposition, "review_handoff"),
                reason: summary.clone(),
            },
            "needs_reconcile" => TransitionAction::CompleteFailed {
                lease_token: None,
                final_stage: "decided".into(),
                error_code: "needs_reconcile".into(),
                detail: summary.clone(),
                usage: None,
            },
            _ => TransitionAction::CompleteSucceeded {
                lease_token: None,
                final_stage: "decided".into(),
                result_revision: candidate_commit,
                summary,
                usage: None,
            },
        };
        commands.push(TransitionCommand {
            sub_event_id: term_event_id,
            node_name: "review.completed".into(),
            actor_id: non_empty_actor(spec.actor_id),
            idempotency_key: format!("review_terminal:{}", spec.lease_token),
            causation_ids: vec![verdict_event_id],
            artifact_sha256: None,
            action: term_action,
        });
    }
    Ok((commands, artifact))
}

/// Actual legacy scheduling target emitted by `coding_schedule_repair`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepairDispatchTarget {
    /// Task ID that will actually be claimed (`task_id` for in-place repair,
    /// or the newly created child task ID when a new workspace is spawned).
    pub target_task_id: Uuid,
    /// Legacy `coding_events.event_id` captured by the legacy JetStream outbox
    /// (`'resumed'` on the parent for in-place repair, or `'queued'` on the child).
    pub dispatch_event_id: Uuid,
}

/// Planned kernel effects on the parent `CodingTask` and any child orchestration for `review_decide`.
#[derive(Clone, Debug)]
pub struct ReviewDecisionPlan {
    pub parent_transition: TransitionCommand,
    pub parent_wakeup: Option<OutboxWakeup>,
    pub retry_review_child: Option<StartOrchestrationCommand>,
    pub repair_child: Option<(StartOrchestrationCommand, OutboxWakeup)>,
}

/// Input specification for mapping `WorkDecisionPort::review_decide` onto kernel commands.
#[derive(Clone, Debug)]
pub struct ParentReviewDecisionSpec<'a> {
    pub task_id: Uuid,
    pub review_id: Uuid,
    pub coding_event_id: Uuid,
    pub owner_id: &'a str,
    pub project_alias: &'a str,
    pub decision: ReviewDecision,
    pub agent_profile: &'a str,
    pub note: &'a str,
    pub actor_id: &'a str,
    pub idempotency_key: &'a str,
    pub retry_review_id: Option<Uuid>,
    pub repair_target: Option<RepairDispatchTarget>,
    pub visibility_boundary: VisibilityBoundary,
}

/// Map `ReviewDecision` (`Approve`, `Repair`, `RetryInfrastructure`, `Escalate`, `Cancel`)
/// onto the parent `CodingTask` orchestration and any successor `PeerReview` or repair child.
pub fn build_parent_review_decision(
    spec: ParentReviewDecisionSpec<'_>,
) -> Result<ReviewDecisionPlan, KernelError> {
    let clean_note = non_empty_text(spec.note, "review decision applied");
    let idem = normalize_kernel_key("review_decide", spec.idempotency_key);
    let actor = non_empty_actor(spec.actor_id);

    match spec.decision {
        ReviewDecision::Approve => Ok(ReviewDecisionPlan {
            parent_transition: TransitionCommand {
                sub_event_id: spec.coding_event_id,
                node_name: "coding.review_approved".into(),
                actor_id: actor,
                idempotency_key: idem,
                causation_ids: vec![spec.review_id],
                artifact_sha256: None,
                action: TransitionAction::EnqueueStage {
                    stage: "publication".into(),
                    queue: PUBLICATION_MERGE_QUEUE.into(),
                    reason: Some(clean_note),
                },
            },
            parent_wakeup: None,
            retry_review_child: None,
            repair_child: None,
        }),
        ReviewDecision::Repair => {
            let queue = coding_queue_name(spec.agent_profile);
            let target = spec.repair_target.unwrap_or(RepairDispatchTarget {
                target_task_id: spec.task_id,
                dispatch_event_id: spec.coding_event_id,
            });
            if target.target_task_id != spec.task_id {
                let child_wakeup = task_dispatch_wakeup(
                    target.dispatch_event_id,
                    target.target_task_id,
                    spec.agent_profile,
                )?;
                let mut metadata = BTreeMap::new();
                metadata.insert("mode".into(), "implement".into());
                metadata.insert("agent_profile".into(), spec.agent_profile.to_string());
                metadata.insert("parent_task_id".into(), spec.task_id.to_string());
                metadata.insert("repair_source_review_id".into(), spec.review_id.to_string());
                let child_cmd = StartOrchestrationCommand {
                    correlation_id: target.target_task_id,
                    parent_correlation_id: Some(spec.task_id),
                    sub_event_id: target.dispatch_event_id,
                    owner_id: spec.owner_id.to_string(),
                    project_alias: spec.project_alias.to_string(),
                    lifecycle_kind: LifecycleKind::CodingTask,
                    visibility_boundary: spec.visibility_boundary,
                    initial_stage: "repair".into(),
                    initial_queue: Some(queue),
                    policy_digest: None,
                    overview: json!({
                        "mode": "implement",
                        "agent_profile": spec.agent_profile,
                        "parent_task_id": spec.task_id.to_string(),
                        "repair_source_review_id": spec.review_id.to_string(),
                    }),
                    node_name: "coding.repair_child_queued".into(),
                    actor_id: actor.clone(),
                    idempotency_key: format!("repair_child:{}", target.target_task_id),
                    causation_ids: vec![spec.review_id],
                    artifact_sha256: None,
                    title: "Repair task".into(),
                    base_revision: None,
                    metadata,
                };
                return Ok(ReviewDecisionPlan {
                    parent_transition: TransitionCommand {
                        sub_event_id: spec.coding_event_id,
                        node_name: "coding.repair_delegated".into(),
                        actor_id: actor,
                        idempotency_key: idem,
                        causation_ids: vec![spec.review_id],
                        artifact_sha256: None,
                        action: TransitionAction::BlockStage {
                            lease_token: None,
                            blocker_code: "delegated_repair".into(),
                            detail: clean_note,
                        },
                    },
                    parent_wakeup: None,
                    retry_review_child: None,
                    repair_child: Some((child_cmd, child_wakeup)),
                });
            }
            let wakeup =
                task_dispatch_wakeup(target.dispatch_event_id, spec.task_id, spec.agent_profile)?;
            Ok(ReviewDecisionPlan {
                parent_transition: TransitionCommand {
                    sub_event_id: target.dispatch_event_id,
                    node_name: "coding.repair_queued".into(),
                    actor_id: actor,
                    idempotency_key: idem,
                    causation_ids: vec![spec.review_id],
                    artifact_sha256: None,
                    action: TransitionAction::EnqueueStage {
                        stage: "repair".into(),
                        queue,
                        reason: Some(clean_note),
                    },
                },
                parent_wakeup: Some(wakeup),
                retry_review_child: None,
                repair_child: None,
            })
        }
        ReviewDecision::RetryInfrastructure => {
            let child = spec.retry_review_id.map(|new_rev_id| {
                let child_ev_id = Uuid::new_v5(
                    &Uuid::NAMESPACE_URL,
                    format!("retry_review_start:{new_rev_id}").as_bytes(),
                );
                build_review_start(ReviewStartSpec {
                    review_id: new_rev_id,
                    task_id: spec.task_id,
                    sub_event_id: child_ev_id,
                    owner_id: spec.owner_id.to_string(),
                    project_alias: spec.project_alias.to_string(),
                    phase: "local".into(),
                    base_revision: None,
                    attempt_id: None,
                    actor_id: actor.clone(),
                    visibility_boundary: spec.visibility_boundary,
                })
            });
            Ok(ReviewDecisionPlan {
                parent_transition: TransitionCommand {
                    sub_event_id: spec.coding_event_id,
                    node_name: "coding.review_retried".into(),
                    actor_id: actor,
                    idempotency_key: idem,
                    causation_ids: vec![spec.review_id],
                    artifact_sha256: None,
                    action: TransitionAction::BlockStage {
                        lease_token: None,
                        blocker_code: "awaiting_review_retry".into(),
                        detail: clean_note,
                    },
                },
                parent_wakeup: None,
                retry_review_child: child,
                repair_child: None,
            })
        }
        ReviewDecision::Escalate => Ok(ReviewDecisionPlan {
            parent_transition: TransitionCommand {
                sub_event_id: spec.coding_event_id,
                node_name: "coding.escalated".into(),
                actor_id: actor,
                idempotency_key: idem,
                causation_ids: vec![spec.review_id],
                artifact_sha256: None,
                action: TransitionAction::Escalate {
                    cause_code: "review_escalated".into(),
                    reason: clean_note,
                },
            },
            parent_wakeup: None,
            retry_review_child: None,
            repair_child: None,
        }),
        ReviewDecision::Cancel => Ok(ReviewDecisionPlan {
            parent_transition: TransitionCommand {
                sub_event_id: spec.coding_event_id,
                node_name: "coding.review_cancelled".into(),
                actor_id: actor,
                idempotency_key: idem,
                causation_ids: vec![spec.review_id],
                artifact_sha256: None,
                action: TransitionAction::Cancel { reason: clean_note },
            },
            parent_wakeup: None,
            retry_review_child: None,
            repair_child: None,
        }),
    }
}
