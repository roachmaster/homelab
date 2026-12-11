//! Single-transaction ACID dual-write bridges from coding worker paths onto `PgKernelStore`.

use super::kernel_dual_write::{
    ensure_coding_head_tx, now_ms, recipe_visibility_evidence, BoundaryEvidence, SeedSpec,
};
use super::kernel_store::PgKernelStore;
use super::worker::{Claim, PublishReceipt};
use crate::error::AdapterError;
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_work::kernel::{
    build_coding_checkpoint, build_coding_claim_spec, build_coding_publish, build_coding_stop,
    build_review_start, coding_queue_name, normalize_stage_name, CodingPublishSpec, KernelError,
    KernelStoreRequest, KernelStoreResponse, OrchestrationHead, OrchestrationStatus,
    ReviewStartSpec, TransitionAction, TransitionCommand, VisibilityBoundary,
    DEFAULT_CODING_LEASE_TTL_SECS,
};
use serde_json::Value;
use uuid::Uuid;

fn claim_visibility_evidence(claim: &Claim) -> BoundaryEvidence {
    match recipe_visibility_evidence(&claim.recipe) {
        Some(boundary) => BoundaryEvidence::TaskPinned(boundary),
        None => BoundaryEvidence::None,
    }
}

fn parse_sql_rfc3339_utc(raw: &str, label: &str) -> Result<DateTime<Utc>, AdapterError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| {
            AdapterError::Protocol(format!("{label} is not a valid RFC3339 timestamp: `{raw}`"))
        })
}

/// Read the authoritative SQL `lease_expires_at` (capped by `deadline_at` when non-null)
/// on `forge_agent.coding_attempts`, returning `None` if the row is absent or already cleared.
pub(crate) fn try_read_attempt_lease_expiry_tx(
    tx: &mut Tx<'_, '_>,
    attempt_id: Uuid,
    attempt_token: Uuid,
) -> Result<Option<DateTime<Utc>>, AdapterError> {
    let rows = tx.query_rows(
        "SELECT CASE \
                  WHEN lease_expires_at IS NULL THEN NULL \
                  WHEN deadline_at IS NULL THEN lease_expires_at \
                  ELSE LEAST(lease_expires_at, deadline_at) \
                END AS lease_expires_at \
           FROM forge_agent.coding_attempts \
          WHERE attempt_id = $1 AND attempt_token = $2",
        &[&attempt_id, &attempt_token],
    )?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    row.try_get("lease_expires_at")
        .map_err(|e| AdapterError::Protocol(e.to_string()))
}

/// Read the authoritative SQL `lease_expires_at` committed on `forge_agent.coding_attempts`.
pub(crate) fn read_attempt_lease_expiry_tx(
    tx: &mut Tx<'_, '_>,
    attempt_id: Uuid,
    attempt_token: Uuid,
) -> Result<DateTime<Utc>, AdapterError> {
    try_read_attempt_lease_expiry_tx(tx, attempt_id, attempt_token)?.ok_or_else(|| {
        AdapterError::Protocol(format!(
            "coding attempt `{attempt_id}` missing or NULL authoritative lease_expires_at"
        ))
    })
}

pub(super) fn to_adapter_err(err: KernelError) -> AdapterError {
    match err {
        KernelError::Conflict(m) => AdapterError::OutcomeConflict(m),
        KernelError::Unauthorized(m) => AdapterError::AccessDenied(m),
        KernelError::NotFound(m) | KernelError::Validation(m) | KernelError::PayloadCodec(m) => {
            AdapterError::Protocol(m)
        }
        KernelError::Store(m) => AdapterError::Unavailable(m),
    }
}

/// Ensure a claimed `CodingTask` head holds the active `(attempt_id, attempt_token)` lease
/// with the exact SQL-returned `authoritative_lease_expires_at`.
fn ensure_coding_leased_tx(
    tx: &mut Tx<'_, '_>,
    owner_id: &str,
    claim: &Claim,
    task_id: Uuid,
    authoritative_lease_expires_at: DateTime<Utc>,
    now_unix_ms: i64,
    allow_recovery: bool,
) -> Result<OrchestrationHead, KernelError> {
    let mut head = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id,
            owner_id,
            project_alias: &claim.project_alias,
            mode: &claim.mode,
            agent_profile: &claim.agent_profile,
            base_revision: Some(&claim.base_revision),
            actor_id: &claim.worker_id,
            visibility_evidence: claim_visibility_evidence(claim),
        },
        now_unix_ms,
    )?;
    if head.status == OrchestrationStatus::Leased && head.lease_token == Some(claim.attempt_token) {
        if let Some(renewed) = PgKernelStore::renew_lease_until_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            task_id,
            claim.attempt_token,
            authoritative_lease_expires_at,
        )? {
            return Ok(renewed);
        }
    }
    let target_queue = coding_queue_name(&claim.agent_profile);
    let needs_requeue = head.status != OrchestrationStatus::Queued
        || head.assigned_queue.as_deref() != Some(target_queue.as_str());
    if needs_requeue && head.status != OrchestrationStatus::Succeeded {
        let queue_key = if allow_recovery {
            format!("preclaim_queue:{}:{}", claim.attempt_id, head.last_seq)
        } else {
            format!("preclaim_queue:{}", claim.attempt_id)
        };
        let req_ev = Uuid::new_v5(&Uuid::NAMESPACE_URL, queue_key.as_bytes());
        let cmd = TransitionCommand {
            sub_event_id: req_ev,
            node_name: "coding.queue_handoff".into(),
            actor_id: claim.worker_id.clone(),
            idempotency_key: queue_key,
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::EnqueueStage {
                stage: normalize_stage_name(&claim.mode, "implement"),
                queue: target_queue,
                reason: Some("reconciled_queue_handoff".into()),
            },
        };
        if let KernelStoreResponse::Committed(step) = PgKernelStore::execute_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            KernelStoreRequest::Transition {
                correlation_id: task_id,
                expected_version: head.version,
                expected_last_seq: head.last_seq,
                command: cmd,
                artifact: None,
                wakeup: None,
                now_unix_ms,
            },
        )? {
            head = step.head;
        }
    }
    let spec = build_coding_claim_spec(
        &claim.agent_profile,
        &claim.worker_id,
        claim.attempt_id,
        claim.attempt_token,
        DEFAULT_CODING_LEASE_TTL_SECS,
        now_unix_ms,
    );
    let claimed = if allow_recovery {
        PgKernelStore::recover_claim_by_id_at_expiry_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            task_id,
            spec,
            authoritative_lease_expires_at,
        )?
    } else {
        PgKernelStore::claim_by_id_at_expiry_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            task_id,
            spec,
            authoritative_lease_expires_at,
        )?
    };
    match claimed {
        Some(c) => Ok(c.head),
        None => Ok(head),
    }
}

/// Same-transaction dual-write when a coding worker claims an attempt (`claim` / `claim_dispatch`).
pub(crate) fn on_worker_claim(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    claim: &Claim,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let task_id = Uuid::parse_str(&claim.task_id)
        .map_err(|_| AdapterError::Protocol("claimed task_id is not a UUID".into()))?;
    let mut sql_exp = parse_sql_rfc3339_utc(&claim.lease_expires_at, "claim.lease_expires_at")?;
    if let Ok(deadline) = parse_sql_rfc3339_utc(&claim.deadline_at, "claim.deadline_at") {
        sql_exp = sql_exp.min(deadline);
    }
    let ts = now_ms();
    ensure_coding_leased_tx(tx, owner_id, claim, task_id, sql_exp, ts, false)
        .map(|_| ())
        .map_err(to_adapter_err)
}

/// Same-transaction dual-write when a coding worker renews its attempt lease using
/// the authoritative SQL-committed `lease_expires_at`.
pub(crate) fn on_worker_renew(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    claim: &Claim,
    progress_signal: Option<&str>,
    authoritative_lease_expires_at: DateTime<Utc>,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let Ok(task_id) = Uuid::parse_str(&claim.task_id) else {
        return Ok(());
    };
    let ts = now_ms();
    let renewed = PgKernelStore::renew_lease_until_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        task_id,
        claim.attempt_token,
        authoritative_lease_expires_at,
    )
    .map_err(to_adapter_err)?;
    let head = match renewed {
        Some(head) => head,
        None => {
            // Reconcile pre-cutover active legacy leases that have no kernel head yet,
            // but fail closed if the kernel head already holds a different lease or state.
            let existing = PgKernelStore::load_head_in_tx(
                tx,
                owner_id,
                VisibilityBoundary::Internal,
                task_id,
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
                    "kernel lease expired or superseded during worker renew".into(),
                ));
            }
            ensure_coding_leased_tx(
                tx,
                owner_id,
                claim,
                task_id,
                authoritative_lease_expires_at,
                ts,
                true,
            )
            .map_err(to_adapter_err)?
        }
    };
    if let Some(sig) = progress_signal {
        let trimmed = sig.trim();
        if !trimmed.is_empty() {
            let sub_id = Uuid::new_v4();
            let idem = format!("signal:{sub_id}");
            let cmd = build_coding_checkpoint(
                sub_id,
                &claim.worker_id,
                claim.attempt_token,
                0,
                trimmed,
                &idem,
                None,
            );
            PgKernelStore::execute_in_tx(
                tx,
                owner_id,
                VisibilityBoundary::Internal,
                KernelStoreRequest::Transition {
                    correlation_id: task_id,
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
    }
    Ok(())
}

/// Same-transaction dual-write when a coding worker emits a checkpoint or progress update.
pub(crate) fn on_worker_checkpoint(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    claim: &Claim,
    step_index: u32,
    summary: &str,
    idem_suffix: &str,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let task_id = Uuid::parse_str(&claim.task_id)
        .map_err(|_| AdapterError::Protocol("checkpoint task_id is not a UUID".into()))?;
    let ts = now_ms();
    let sub_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("ckpt:{}:{idem_suffix}", claim.attempt_id).as_bytes(),
    );
    let cmd = build_coding_checkpoint(
        sub_id,
        &claim.worker_id,
        claim.attempt_token,
        step_index,
        summary,
        idem_suffix,
        None,
    );
    if PgKernelStore::has_event_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        task_id,
        &cmd.idempotency_key,
    )
    .map_err(to_adapter_err)?
    {
        return Ok(());
    }
    let head = match PgKernelStore::load_head_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        task_id,
        true,
    )
    .map_err(to_adapter_err)?
    {
        Some(h)
            if h.status == OrchestrationStatus::Leased
                && h.lease_token == Some(claim.attempt_token) =>
        {
            h
        }
        _ => {
            let sql_exp = read_attempt_lease_expiry_tx(tx, claim.attempt_id, claim.attempt_token)?;
            ensure_coding_leased_tx(tx, owner_id, claim, task_id, sql_exp, ts, true)
                .map_err(to_adapter_err)?
        }
    };
    PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command: cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: ts,
        },
    )
    .map(|_| ())
    .map_err(to_adapter_err)
}

/// Same-transaction dual-write when a coding worker publishes its attempt outcome.
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_worker_publish(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    claim: &Claim,
    receipt: &PublishReceipt,
    manifest_json: Option<&Value>,
    usage_json: Option<&Value>,
    summary: &str,
    failure_cause: Option<&str>,
    pre_publish_lease_expires_at: Option<DateTime<Utc>>,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let ts = now_ms();
    let review_required = receipt.status != "completed";
    let sub_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("publish:{}", claim.attempt_id).as_bytes(),
    );
    let result_rev = receipt.result.as_ref().map(|r| r.sha256.clone());
    let (cmd, artifact) = build_coding_publish(CodingPublishSpec {
        sub_event_id: sub_id,
        attempt_id: claim.attempt_id,
        attempt_token: claim.attempt_token,
        worker_id: &claim.worker_id,
        mode: &claim.mode,
        review_required,
        outcome: &receipt.outcome,
        summary,
        failure_cause,
        result_revision: result_rev,
        manifest_json,
        usage_json,
    })
    .map_err(to_adapter_err)?;

    // Resolve an already-committed publish replay BEFORE any lease or requeue side effects,
    // so retrying a publish on an awaiting_review (Blocked) head never emits a spurious requeue.
    if PgKernelStore::has_event_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        receipt.task_id,
        &cmd.idempotency_key,
    )
    .map_err(to_adapter_err)?
    {
        return Ok(());
    }

    let head = match PgKernelStore::load_head_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        receipt.task_id,
        true,
    )
    .map_err(to_adapter_err)?
    {
        Some(h)
            if h.status == OrchestrationStatus::Leased
                && h.lease_token == Some(claim.attempt_token) =>
        {
            h
        }
        _ => {
            let sql_exp = pre_publish_lease_expires_at.ok_or_else(|| {
                AdapterError::Protocol(format!(
                    "coding attempt `{}` missing authoritative pre-publish lease_expires_at for mirror recovery",
                    claim.attempt_id
                ))
            })?;
            ensure_coding_leased_tx(tx, owner_id, claim, receipt.task_id, sql_exp, ts, true)
                .map_err(to_adapter_err)?
        }
    };

    PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Transition {
            correlation_id: receipt.task_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command: cmd,
            artifact,
            wakeup: None,
            now_unix_ms: ts,
        },
    )
    .map(|_| ())
    .map_err(to_adapter_err)
}

/// Same-transaction dual-write when a coding worker records an interrupted attempt stop.
pub(crate) fn on_worker_stop(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    claim: &Claim,
    summary: &str,
    cause: &str,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let task_id = Uuid::parse_str(&claim.task_id)
        .map_err(|_| AdapterError::Protocol("stop task_id is not a UUID".into()))?;
    let ts = now_ms();
    let head = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id,
            owner_id,
            project_alias: &claim.project_alias,
            mode: &claim.mode,
            agent_profile: &claim.agent_profile,
            base_revision: Some(&claim.base_revision),
            actor_id: &claim.worker_id,
            visibility_evidence: claim_visibility_evidence(claim),
        },
        ts,
    )
    .map_err(to_adapter_err)?;
    if head.status.is_terminal() {
        return Ok(());
    }
    let sub_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("stop:{}", claim.attempt_id).as_bytes(),
    );
    let cmd = build_coding_stop(sub_id, claim.attempt_id, &claim.worker_id, cause, summary);
    PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command: cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: ts,
        },
    )
    .map(|_| ())
    .map_err(to_adapter_err)
}

/// Same-transaction dual-write when `WorkerApi::queue_review` queues a child review row.
pub(crate) fn on_worker_queue_review(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    claim: &Claim,
    review_id_text: &str,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let task_id = Uuid::parse_str(&claim.task_id)
        .map_err(|_| AdapterError::Protocol("queue_review task_id is not a UUID".into()))?;
    let review_id = Uuid::parse_str(review_id_text)
        .map_err(|_| AdapterError::Protocol("queued review_id is not a UUID".into()))?;
    let ts = now_ms();
    let parent = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id,
            owner_id,
            project_alias: &claim.project_alias,
            mode: &claim.mode,
            agent_profile: &claim.agent_profile,
            base_revision: Some(&claim.base_revision),
            actor_id: &claim.worker_id,
            visibility_evidence: claim_visibility_evidence(claim),
        },
        ts,
    )
    .map_err(to_adapter_err)?;

    let sub_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("review_start:{review_id}").as_bytes(),
    );
    let start_cmd = build_review_start(ReviewStartSpec {
        review_id,
        task_id,
        sub_event_id: sub_id,
        owner_id: owner_id.to_string(),
        project_alias: claim.project_alias.clone(),
        phase: "local".into(),
        base_revision: Some(claim.base_revision.clone()),
        attempt_id: Some(claim.attempt_id),
        actor_id: claim.worker_id.clone(),
        visibility_boundary: parent.visibility_boundary,
    });
    PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Start {
            command: start_cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: ts,
        },
    )
    .map(|_| ())
    .map_err(to_adapter_err)
}
