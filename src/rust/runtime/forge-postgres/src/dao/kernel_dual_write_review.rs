//! Single-transaction ACID dual-write bridges from peer-review paths onto `PgKernelStore`.

use super::kernel_dual_write::{
    ensure_coding_head_tx, is_external_resource_profile, now_ms, recipe_visibility_evidence,
    BoundaryEvidence, SeedSpec,
};
use super::kernel_dual_write_worker::to_adapter_err;
use super::kernel_store::PgKernelStore;
use crate::error::AdapterError;
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_work::kernel::{
    build_review_claim_spec, build_review_finish, build_review_start, normalize_stage_name,
    KernelError, KernelStoreRequest, KernelStoreResponse, OrchestrationHead, OrchestrationStatus,
    ReviewFinishSpec, ReviewStartSpec, TransitionAction, TransitionCommand, VisibilityBoundary,
    DEFAULT_REVIEW_LEASE_TTL_SECS,
};
use serde_json::Value;
use uuid::Uuid;

fn review_job_visibility_evidence(job: &Value) -> BoundaryEvidence {
    if let Some(boundary) = job.get("visibility_boundary").and_then(Value::as_str) {
        if boundary == "external" {
            return BoundaryEvidence::TaskPinned(VisibilityBoundary::External);
        }
        if boundary == "internal" {
            return BoundaryEvidence::TaskPinned(VisibilityBoundary::Internal);
        }
    }
    if let Some(recipe) = job.get("pinned_recipe") {
        if let Some(boundary) = recipe_visibility_evidence(recipe) {
            return BoundaryEvidence::TaskPinned(boundary);
        }
    }
    if let Some(rp) = job
        .get("resource_profile")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        return BoundaryEvidence::TaskPinned(if is_external_resource_profile(rp) {
            VisibilityBoundary::External
        } else {
            VisibilityBoundary::Internal
        });
    }
    BoundaryEvidence::None
}

/// Read the authoritative SQL `lease_expires_at` on `forge_agent.coding_reviews`,
/// returning `None` if the row is absent or its lease has already been cleared.
pub(crate) fn try_read_review_lease_expiry_tx(
    tx: &mut Tx<'_, '_>,
    review_id: Uuid,
    lease_token: Uuid,
) -> Result<Option<DateTime<Utc>>, AdapterError> {
    let rows = tx.query_rows(
        "SELECT lease_expires_at \
           FROM forge_agent.coding_reviews \
          WHERE review_id = $1 AND lease_token = $2",
        &[&review_id, &lease_token],
    )?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    row.try_get("lease_expires_at")
        .map_err(|e| AdapterError::Protocol(e.to_string()))
}

/// Read the authoritative SQL `lease_expires_at` committed on `forge_agent.coding_reviews`.
pub(crate) fn read_review_lease_expiry_tx(
    tx: &mut Tx<'_, '_>,
    review_id: Uuid,
    lease_token: Uuid,
) -> Result<DateTime<Utc>, AdapterError> {
    try_read_review_lease_expiry_tx(tx, review_id, lease_token)?.ok_or_else(|| {
        AdapterError::Protocol(format!(
            "coding review `{review_id}` missing or NULL authoritative lease_expires_at"
        ))
    })
}

#[allow(clippy::too_many_arguments)]
fn ensure_review_head_tx(
    tx: &mut Tx<'_, '_>,
    owner_id: &str,
    review_id: Uuid,
    task_id: Uuid,
    project_alias: &str,
    agent_profile: &str,
    phase: &str,
    base_revision: Option<&str>,
    attempt_id: Option<Uuid>,
    actor_id: &str,
    parent_boundary: BoundaryEvidence,
    now_unix_ms: i64,
) -> Result<OrchestrationHead, KernelError> {
    let parent = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id,
            owner_id,
            project_alias,
            mode: "implement",
            agent_profile,
            base_revision,
            actor_id,
            visibility_evidence: parent_boundary,
        },
        now_unix_ms,
    )?;
    if let Some(mut existing) =
        PgKernelStore::load_head_in_tx(tx, owner_id, VisibilityBoundary::Internal, review_id, true)?
    {
        if existing.visibility_boundary == VisibilityBoundary::Internal
            && parent.visibility_boundary == VisibilityBoundary::External
        {
            PgKernelStore::promote_boundary_to_external_in_tx(tx, owner_id, review_id)?;
            existing.visibility_boundary = VisibilityBoundary::External;
        }
        return Ok(existing);
    }
    let sub_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("review_start:{review_id}").as_bytes(),
    );
    let cmd = build_review_start(ReviewStartSpec {
        review_id,
        task_id,
        sub_event_id: sub_id,
        owner_id: owner_id.to_string(),
        project_alias: project_alias.to_string(),
        phase: phase.to_string(),
        base_revision: base_revision.map(str::to_string),
        attempt_id,
        actor_id: actor_id.to_string(),
        visibility_boundary: parent.visibility_boundary,
    });
    match PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Start {
            command: cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms,
        },
    )? {
        KernelStoreResponse::Committed(c) => Ok(c.head),
        _ => Err(KernelError::Store(
            "unexpected review Start response".into(),
        )),
    }
}

/// Same-transaction dual-write when `PgPublicationStore::review_claim*` leases a review job,
/// persisting the exact SQL-committed `authoritative_lease_expires_at`.
pub(crate) fn on_review_claim(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    worker_id: &str,
    job: &Value,
    authoritative_lease_expires_at: DateTime<Utc>,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let parse = |key: &str| {
        job.get(key)
            .and_then(Value::as_str)
            .and_then(|s| Uuid::parse_str(s).ok())
            .ok_or_else(|| AdapterError::Protocol(format!("claimed review lacks {key}")))
    };
    let review_id = parse("review_id")?;
    let task_id = parse("task_id")?;
    let lease_token = parse("lease_token")?;
    let attempt_id = job
        .get("attempt_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    let project_alias = job
        .get("project_alias")
        .and_then(Value::as_str)
        .unwrap_or("homelab");
    let phase = job.get("phase").and_then(Value::as_str).unwrap_or("local");
    let agent_profile = job
        .get("agent_profile")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("codex");
    let base_rev = job.get("base_revision").and_then(Value::as_str);
    let ts = now_ms();

    let head = ensure_review_head_tx(
        tx,
        owner_id,
        review_id,
        task_id,
        project_alias,
        agent_profile,
        phase,
        base_rev,
        attempt_id,
        worker_id,
        review_job_visibility_evidence(job),
        ts,
    )
    .map_err(to_adapter_err)?;
    if head.status.is_terminal() {
        return Ok(());
    }
    if head.status == OrchestrationStatus::Leased
        && head.lease_token == Some(lease_token)
        && PgKernelStore::renew_lease_until_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            review_id,
            lease_token,
            authoritative_lease_expires_at,
        )
        .map_err(to_adapter_err)?
        .is_some()
    {
        return Ok(());
    }
    if head.status != OrchestrationStatus::Queued {
        let req_ev = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("prereview_queue:{lease_token}").as_bytes(),
        );
        let cmd = TransitionCommand {
            sub_event_id: req_ev,
            node_name: "review.requeued".into(),
            actor_id: worker_id.to_string(),
            idempotency_key: format!("prereview_queue:{lease_token}"),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::EnqueueStage {
                stage: normalize_stage_name(phase, "local"),
                queue: forge_work::kernel::REVIEW_QUEUE_NAME.into(),
                reason: Some("lease_takeover".into()),
            },
        };
        PgKernelStore::execute_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            KernelStoreRequest::Transition {
                correlation_id: review_id,
                expected_version: head.version,
                expected_last_seq: head.last_seq,
                command: cmd,
                artifact: None,
                wakeup: None,
                now_unix_ms: ts,
            },
        )
        .map_err(to_adapter_err)?;
    }

    let spec = build_review_claim_spec(worker_id, lease_token, DEFAULT_REVIEW_LEASE_TTL_SECS, ts);
    PgKernelStore::claim_by_id_at_expiry_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        review_id,
        spec,
        authoritative_lease_expires_at,
    )
    .map(|_| ())
    .map_err(to_adapter_err)
}

/// Same-transaction dual-write when `PgReviewStore::review_renew` extends a review lease,
/// persisting the exact SQL-committed `authoritative_lease_expires_at`.
pub(crate) fn on_review_renew(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    review_id: Uuid,
    lease_token: Uuid,
    job: &Value,
    authoritative_lease_expires_at: DateTime<Utc>,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let renewed = PgKernelStore::renew_lease_until_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        review_id,
        lease_token,
        authoritative_lease_expires_at,
    )
    .map_err(to_adapter_err)?;
    match renewed {
        Some(_) => Ok(()),
        None => {
            let existing = PgKernelStore::load_head_in_tx(
                tx,
                owner_id,
                VisibilityBoundary::Internal,
                review_id,
                true,
            )
            .map_err(to_adapter_err)?;
            let can_seed_or_rebind = match existing {
                None => true,
                Some(ref h) if h.status == OrchestrationStatus::Queued => true,
                Some(_) => false,
            };
            if !can_seed_or_rebind {
                return Err(AdapterError::OutcomeConflict(
                    "kernel review lease expired or superseded during review renew".into(),
                ));
            }
            on_review_claim(
                tx,
                true,
                owner_id,
                "reconciler",
                job,
                authoritative_lease_expires_at,
            )
        }
    }
}

/// Same-transaction dual-write when `PgReviewStore::review_finish` commits a review verdict.
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_review_finish(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    review_id: Uuid,
    lease_token: Uuid,
    job: &Value,
    outcome: &Value,
    receipt: &Value,
    pre_finish_lease_expires_at: Option<DateTime<Utc>>,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let Some(task_id) = job
        .get("task_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
    else {
        return Ok(());
    };
    let project_alias = job
        .get("project_alias")
        .and_then(Value::as_str)
        .unwrap_or("homelab");
    let phase = job.get("phase").and_then(Value::as_str).unwrap_or("local");
    let agent_profile = job
        .get("agent_profile")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("codex");
    let base_rev = job.get("base_revision").and_then(Value::as_str);
    let attempt_id = job
        .get("attempt_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    let ts = now_ms();

    let receipt_status = receipt
        .get("status")
        .and_then(Value::as_str)
        .or_else(|| outcome.get("disposition").and_then(Value::as_str))
        .unwrap_or("awaiting_review");
    let (cmds, mut artifact) = build_review_finish(ReviewFinishSpec {
        review_id,
        lease_token,
        actor_id: "reconciler",
        outcome,
        receipt_status,
    })
    .map_err(to_adapter_err)?;

    if let Some(last_cmd) = cmds.last() {
        if PgKernelStore::has_event_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            review_id,
            &last_cmd.idempotency_key,
        )
        .map_err(to_adapter_err)?
        {
            return Ok(());
        }
    }

    let mut head = ensure_review_head_tx(
        tx,
        owner_id,
        review_id,
        task_id,
        project_alias,
        agent_profile,
        phase,
        base_rev,
        attempt_id,
        "reconciler",
        review_job_visibility_evidence(job),
        ts,
    )
    .map_err(to_adapter_err)?;
    if head.status.is_terminal() {
        return Ok(());
    }
    if head.status != OrchestrationStatus::Leased || head.lease_token != Some(lease_token) {
        let sql_exp = pre_finish_lease_expires_at.ok_or_else(|| {
            AdapterError::Protocol(format!(
                "coding review `{review_id}` missing authoritative pre-finish lease_expires_at for mirror recovery"
            ))
        })?;
        if head.status != OrchestrationStatus::Queued {
            let req_ev = Uuid::new_v5(
                &Uuid::NAMESPACE_URL,
                format!("prereview_finish_queue:{lease_token}").as_bytes(),
            );
            let cmd = TransitionCommand {
                sub_event_id: req_ev,
                node_name: "review.requeued".into(),
                actor_id: "reconciler".into(),
                idempotency_key: format!("prereview_finish_queue:{lease_token}"),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                action: TransitionAction::EnqueueStage {
                    stage: normalize_stage_name(phase, "local"),
                    queue: forge_work::kernel::REVIEW_QUEUE_NAME.into(),
                    reason: Some("lease_recovery_before_finish".into()),
                },
            };
            if let KernelStoreResponse::Committed(step) = PgKernelStore::execute_in_tx(
                tx,
                owner_id,
                VisibilityBoundary::Internal,
                KernelStoreRequest::Transition {
                    correlation_id: review_id,
                    expected_version: head.version,
                    expected_last_seq: head.last_seq,
                    command: cmd,
                    artifact: None,
                    wakeup: None,
                    now_unix_ms: ts,
                },
            )
            .map_err(to_adapter_err)?
            {
                head = step.head;
            }
        }
        let spec =
            build_review_claim_spec("reconciler", lease_token, DEFAULT_REVIEW_LEASE_TTL_SECS, ts);
        if let Some(c) = PgKernelStore::claim_by_id_at_expiry_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            review_id,
            spec,
            sql_exp,
        )
        .map_err(to_adapter_err)?
        {
            head = c.head;
        }
    }

    for cmd in cmds {
        if let KernelStoreResponse::Committed(step) = PgKernelStore::execute_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            KernelStoreRequest::Transition {
                correlation_id: review_id,
                expected_version: head.version,
                expected_last_seq: head.last_seq,
                command: cmd,
                artifact: artifact.take(),
                wakeup: None,
                now_unix_ms: ts,
            },
        )
        .map_err(to_adapter_err)?
        {
            head = step.head;
        }
    }
    Ok(())
}
