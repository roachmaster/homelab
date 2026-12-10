//! Single-transaction ACID dual-write bridges from worker & review paths onto `PgKernelStore`.

use super::kernel_dual_write::{ensure_coding_head_tx, now_ms, SeedSpec};
use super::kernel_store::PgKernelStore;
use super::worker::{Claim, PublishReceipt};
use crate::error::AdapterError;
use crate::tx::Tx;
use chrono::DateTime;
use forge_work::kernel::{
    build_coding_checkpoint, build_coding_claim_spec, build_coding_publish, build_coding_stop,
    build_review_claim_spec, build_review_finish, build_review_start, coding_queue_name,
    normalize_stage_name, CodingPublishSpec, KernelError, KernelStoreRequest, KernelStoreResponse,
    OrchestrationHead, OrchestrationStatus, ReviewFinishSpec, ReviewStartSpec, TransitionAction,
    TransitionCommand, VisibilityBoundary, DEFAULT_CODING_LEASE_TTL_SECS,
    DEFAULT_REVIEW_LEASE_TTL_SECS,
};
use serde_json::Value;
use uuid::Uuid;

fn is_external_resource_profile(resource_profile: &str) -> bool {
    forge_work::pinned_recipe::external_policy(resource_profile).is_some()
        || resource_profile.starts_with("forge-external-")
}

fn claim_visibility_boundary(claim: &Claim) -> VisibilityBoundary {
    let is_external = claim
        .recipe
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|m| m == "external-runner")
        || claim
            .recipe
            .get("resource_profile")
            .and_then(Value::as_str)
            .is_some_and(is_external_resource_profile);
    if is_external {
        VisibilityBoundary::External
    } else {
        VisibilityBoundary::Internal
    }
}

fn review_job_visibility_boundary(job: &Value) -> VisibilityBoundary {
    let explicit_external = job
        .get("visibility_boundary")
        .and_then(Value::as_str)
        .is_some_and(|b| b == "external");
    let recipe_external = job.get("pinned_recipe").is_some_and(|recipe| {
        recipe
            .get("model")
            .and_then(Value::as_str)
            .is_some_and(|m| m == "external-runner")
            || recipe
                .get("resource_profile")
                .and_then(Value::as_str)
                .is_some_and(is_external_resource_profile)
    });
    let top_resource_external = job
        .get("resource_profile")
        .and_then(Value::as_str)
        .is_some_and(is_external_resource_profile);
    if explicit_external || recipe_external || top_resource_external {
        VisibilityBoundary::External
    } else {
        VisibilityBoundary::Internal
    }
}

fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

/// Derive a kernel lease TTL (seconds) bounded by the legacy 60s window and
/// the authoritative `lease_expires_at` / `deadline_at` timestamps so the kernel
/// never retains a live lease past the admitted attempt deadline.
fn coding_lease_ttl_secs(
    now_unix_ms: i64,
    lease_expires_at: Option<&str>,
    deadline_at: Option<&str>,
) -> u64 {
    let default_ms = i64::try_from(DEFAULT_CODING_LEASE_TTL_SECS)
        .unwrap_or(60)
        .saturating_mul(1000);
    let mut target_ms = now_unix_ms.saturating_add(default_ms);
    if let Some(exp_ms) = lease_expires_at.and_then(parse_rfc3339_ms) {
        target_ms = target_ms.min(exp_ms);
    }
    if let Some(dl_ms) = deadline_at.and_then(parse_rfc3339_ms) {
        target_ms = target_ms.min(dl_ms);
    }
    let remaining_ms = target_ms.saturating_sub(now_unix_ms);
    let secs = if remaining_ms <= 0 {
        1
    } else {
        u64::try_from((remaining_ms + 999) / 1000).unwrap_or(1)
    };
    secs.clamp(1, DEFAULT_CODING_LEASE_TTL_SECS)
}

fn to_adapter_err(err: KernelError) -> AdapterError {
    match err {
        KernelError::Conflict(m) => AdapterError::OutcomeConflict(m),
        KernelError::Unauthorized(m) => AdapterError::AccessDenied(m),
        KernelError::NotFound(m) | KernelError::Validation(m) | KernelError::PayloadCodec(m) => {
            AdapterError::Protocol(m)
        }
        KernelError::Store(m) => AdapterError::Unavailable(m),
    }
}

/// Ensure a claimed `CodingTask` head holds the active `(attempt_id, attempt_token)` lease.
fn ensure_coding_leased_tx(
    tx: &mut Tx<'_, '_>,
    owner_id: &str,
    claim: &Claim,
    task_id: Uuid,
    lease_ttl_secs: u64,
    now_unix_ms: i64,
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
            visibility_boundary: claim_visibility_boundary(claim),
        },
        now_unix_ms,
    )?;
    if head.status == OrchestrationStatus::Leased
        && head.lease_token == Some(claim.attempt_token)
        && head
            .lease_expires_at_ms
            .is_some_and(|exp| exp > now_unix_ms)
    {
        return Ok(head);
    }
    let target_queue = coding_queue_name(&claim.agent_profile);
    let needs_requeue = head.status != OrchestrationStatus::Queued
        || head.assigned_queue.as_deref() != Some(target_queue.as_str());
    if needs_requeue && head.status != OrchestrationStatus::Succeeded {
        let req_ev = Uuid::new_v5(
            &Uuid::NAMESPACE_URL,
            format!("preclaim_queue:{}", claim.attempt_id).as_bytes(),
        );
        let cmd = TransitionCommand {
            sub_event_id: req_ev,
            node_name: "coding.queue_handoff".into(),
            actor_id: claim.worker_id.clone(),
            idempotency_key: format!("preclaim_queue:{}", claim.attempt_id),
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
        lease_ttl_secs,
        now_unix_ms,
    );
    match PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::ClaimById {
            correlation_id: task_id,
            spec,
        },
    )? {
        KernelStoreResponse::Claimed(Some(c)) => Ok(c.head),
        _ => Ok(head),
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
    let ts = now_ms();
    let ttl = coding_lease_ttl_secs(ts, Some(&claim.lease_expires_at), Some(&claim.deadline_at));
    ensure_coding_leased_tx(tx, owner_id, claim, task_id, ttl, ts)
        .map(|_| ())
        .map_err(to_adapter_err)
}

/// Same-transaction dual-write when a coding worker renews its attempt lease.
pub(crate) fn on_worker_renew(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    claim: &Claim,
    progress_signal: Option<&str>,
    deadline_override: Option<&str>,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let Ok(task_id) = Uuid::parse_str(&claim.task_id) else {
        return Ok(());
    };
    let ts = now_ms();
    let deadline_ref = deadline_override.or(Some(claim.deadline_at.as_str()));
    let ttl = coding_lease_ttl_secs(ts, None, deadline_ref);
    let resp = PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::RenewLease {
            correlation_id: task_id,
            lease_token: claim.attempt_token,
            lease_ttl_secs: ttl,
            now_unix_ms: ts,
        },
    )
    .map_err(to_adapter_err)?;
    let head = match resp {
        KernelStoreResponse::LeaseRenewed(Some(head)) => head,
        KernelStoreResponse::LeaseRenewed(None) => {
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
            ensure_coding_leased_tx(tx, owner_id, claim, task_id, ttl, ts)
                .map_err(to_adapter_err)?
        }
        _ => {
            return Err(AdapterError::Protocol(
                "unexpected RenewLease response during worker renew".into(),
            ));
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
    let ttl = coding_lease_ttl_secs(ts, None, Some(&claim.deadline_at));
    let head =
        ensure_coding_leased_tx(tx, owner_id, claim, task_id, ttl, ts).map_err(to_adapter_err)?;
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

    let ttl = coding_lease_ttl_secs(ts, None, Some(&claim.deadline_at));
    let head = ensure_coding_leased_tx(tx, owner_id, claim, receipt.task_id, ttl, ts)
        .map_err(to_adapter_err)?;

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
            visibility_boundary: claim_visibility_boundary(claim),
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
            visibility_boundary: claim_visibility_boundary(claim),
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
    parent_boundary: VisibilityBoundary,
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
            visibility_boundary: parent_boundary,
        },
        now_unix_ms,
    )?;
    if let Some(existing) =
        PgKernelStore::load_head_in_tx(tx, owner_id, VisibilityBoundary::Internal, review_id, true)?
    {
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

/// Same-transaction dual-write when `PgPublicationStore::review_claim*` leases a review job.
pub(crate) fn on_review_claim(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    worker_id: &str,
    job: &Value,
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
        review_job_visibility_boundary(job),
        ts,
    )
    .map_err(to_adapter_err)?;
    if head.status.is_terminal() {
        return Ok(());
    }
    if head.status == OrchestrationStatus::Leased
        && head.lease_token == Some(lease_token)
        && head.lease_expires_at_ms.is_some_and(|exp| exp > ts)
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
    PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::ClaimById {
            correlation_id: review_id,
            spec,
        },
    )
    .map(|_| ())
    .map_err(to_adapter_err)
}

/// Same-transaction dual-write when `PgReviewStore::review_renew` extends a review lease.
pub(crate) fn on_review_renew(
    tx: &mut Tx<'_, '_>,
    enabled: bool,
    owner_id: &str,
    review_id: Uuid,
    lease_token: Uuid,
    job: &Value,
) -> Result<(), AdapterError> {
    if !enabled {
        return Ok(());
    }
    let resp = PgKernelStore::execute_in_tx(
        tx,
        owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::RenewLease {
            correlation_id: review_id,
            lease_token,
            lease_ttl_secs: DEFAULT_REVIEW_LEASE_TTL_SECS,
            now_unix_ms: now_ms(),
        },
    )
    .map_err(to_adapter_err)?;
    match resp {
        KernelStoreResponse::LeaseRenewed(Some(_)) => Ok(()),
        KernelStoreResponse::LeaseRenewed(None) => {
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
            on_review_claim(tx, true, owner_id, "reconciler", job)
        }
        _ => Err(AdapterError::Protocol(
            "unexpected RenewLease response during review renew".into(),
        )),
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
        review_job_visibility_boundary(job),
        ts,
    )
    .map_err(to_adapter_err)?;
    if head.status.is_terminal() {
        return Ok(());
    }
    if head.status != OrchestrationStatus::Leased || head.lease_token != Some(lease_token) {
        let spec =
            build_review_claim_spec("reconciler", lease_token, DEFAULT_REVIEW_LEASE_TTL_SECS, ts);
        if let KernelStoreResponse::Claimed(Some(c)) = PgKernelStore::execute_in_tx(
            tx,
            owner_id,
            VisibilityBoundary::Internal,
            KernelStoreRequest::ClaimById {
                correlation_id: review_id,
                spec,
            },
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
