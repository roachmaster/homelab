//! Single-transaction ACID dual-write bridges from coding admission/control onto `PgKernelStore`.

pub(crate) use super::kernel_dual_write_worker::{
    on_review_claim, on_review_finish, on_review_renew, on_worker_checkpoint, on_worker_claim,
    on_worker_publish, on_worker_queue_review, on_worker_renew, on_worker_stop,
};
use super::kernel_store::PgKernelStore;
use super::kernel_store_rows::map_adapter_err;
use crate::tx::Tx;
use crate::work_store::PgWorkStore;
use chrono::Utc;
use forge_work::decision_requests::{ReviewDecideRequest, ReviewDecision};
use forge_work::kernel::{
    build_coding_accept, build_coding_cancel, build_coding_resume, build_coding_start,
    build_parent_review_decision, coding_queue_name, normalize_stage_name, CodingStartSpec,
    KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind, OrchestrationHead,
    OrchestrationStatus, ParentReviewDecisionSpec, RepairDispatchTarget, StartOrchestrationCommand,
    VisibilityBoundary,
};
use forge_work::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

pub(super) fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn to_work_err(err: KernelError) -> forge_work::WorkError {
    match err {
        KernelError::Conflict(_) => forge_work::WorkError::rejected(409, "revision_conflict"),
        KernelError::NotFound(_) => forge_work::WorkError::not_found("task"),
        KernelError::Unauthorized(_) => forge_work::WorkError::rejected(403, "denied"),
        KernelError::Validation(_) | KernelError::PayloadCodec(_) => {
            forge_work::WorkError::rejected(400, "invalid_request")
        }
        KernelError::Store(msg) => forge_work::WorkError::store(&msg),
    }
}

fn is_hex64(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

const FROZEN_POLICY_KIND: &str = "workflow_snapshot";

fn store_visibility_boundary(store: &PgWorkStore, agent_profile: &str) -> VisibilityBoundary {
    let is_external = store
        .catalog
        .as_ref()
        .and_then(|config| config.profile(agent_profile))
        .is_some_and(|profile| profile.is_external());
    if is_external {
        VisibilityBoundary::External
    } else {
        VisibilityBoundary::Internal
    }
}

pub(super) struct SeedSpec<'a> {
    pub task_id: Uuid,
    pub owner_id: &'a str,
    pub project_alias: &'a str,
    pub mode: &'a str,
    pub agent_profile: &'a str,
    pub base_revision: Option<&'a str>,
    pub actor_id: &'a str,
    pub visibility_boundary: VisibilityBoundary,
}

/// Ensure a parent `CodingTask` orchestration exists in `forge_kernel.orchestrations`
/// so rolling upgrades or raw-SQL-seeded fixtures transition without missing-head errors.
pub(super) fn ensure_coding_head_tx(
    tx: &mut Tx<'_, '_>,
    seed: SeedSpec<'_>,
    now_unix_ms: i64,
) -> Result<OrchestrationHead, KernelError> {
    if let Some(existing) = PgKernelStore::load_head_in_tx(
        tx,
        seed.owner_id,
        VisibilityBoundary::Internal,
        seed.task_id,
        true,
    )? {
        return Ok(existing);
    }
    let sub_event_id = Uuid::new_v5(
        &Uuid::NAMESPACE_URL,
        format!("seed_coding:{}", seed.task_id).as_bytes(),
    );
    let stage = normalize_stage_name(seed.mode, "implement");
    let queue = coding_queue_name(seed.agent_profile);
    let mut metadata = BTreeMap::new();
    metadata.insert("seeded".into(), "true".into());
    metadata.insert("mode".into(), seed.mode.to_string());
    metadata.insert("agent_profile".into(), seed.agent_profile.to_string());

    let cmd = StartOrchestrationCommand {
        correlation_id: seed.task_id,
        parent_correlation_id: None,
        sub_event_id,
        owner_id: seed.owner_id.to_string(),
        project_alias: seed.project_alias.to_string(),
        lifecycle_kind: LifecycleKind::CodingTask,
        visibility_boundary: seed.visibility_boundary,
        initial_stage: stage,
        initial_queue: Some(queue),
        policy_digest: None,
        overview: json!({
            "seeded": true,
            "mode": seed.mode,
            "agent_profile": seed.agent_profile,
        }),
        node_name: "coding.seeded".into(),
        actor_id: if seed.actor_id.trim().is_empty() {
            "system".into()
        } else {
            seed.actor_id.to_string()
        },
        idempotency_key: format!("seed_start:{}", seed.task_id),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        title: "Seeded coding task".into(),
        base_revision: seed.base_revision.map(str::to_string),
        metadata,
    };
    match PgKernelStore::execute_in_tx(
        tx,
        seed.owner_id,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Start {
            command: cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms,
        },
    )? {
        KernelStoreResponse::Committed(c) => Ok(c.head),
        _ => Err(KernelError::Store("unexpected seed Start response".into())),
    }
}

/// Same-transaction dual-write on `WorkAdmissionPort::submit`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_submit(
    tx: &mut Tx<'_, '_>,
    store: &PgWorkStore,
    request: &SubmitRequest,
    task_id: Uuid,
    title: &str,
    defect: &Option<Value>,
    effective_snapshot: Option<&Value>,
    is_external: bool,
    coding_event_id: Uuid,
) -> Result<(), forge_work::WorkError> {
    if !store.kernel_dual_write {
        return Ok(());
    }
    let mut frozen_digest: Option<String> = None;
    if let Some(snapshot) = effective_snapshot {
        if let Some(digest) = snapshot
            .get("policy_digest")
            .and_then(Value::as_str)
            .filter(|d| is_hex64(d))
        {
            if !snapshot.is_object() {
                return Err(to_work_err(KernelError::Validation(
                    "frozen policy spec must be a JSON object".into(),
                )));
            }
            let inserted = tx
                .execute_count(
                    "INSERT INTO forge_kernel.frozen_policies \
                     (policy_digest, policy_kind, spec) \
                     VALUES ($1, $2, $3) ON CONFLICT (policy_digest) DO NOTHING",
                    &[&digest, &FROZEN_POLICY_KIND, &snapshot],
                )
                .map_err(map_adapter_err)
                .map_err(to_work_err)?;
            if inserted == 0 {
                let rows = tx
                    .query_rows(
                        "SELECT policy_kind, spec FROM forge_kernel.frozen_policies \
                          WHERE policy_digest = $1",
                        &[&digest],
                    )
                    .map_err(map_adapter_err)
                    .map_err(to_work_err)?;
                let Some(row) = rows.first() else {
                    return Err(to_work_err(KernelError::Conflict(format!(
                        "frozen policy `{digest}` missing after conflict"
                    ))));
                };
                let existing_kind: String = row
                    .try_get("policy_kind")
                    .map_err(|e| to_work_err(KernelError::Store(e.to_string())))?;
                let existing_spec: Value = row
                    .try_get("spec")
                    .map_err(|e| to_work_err(KernelError::Store(e.to_string())))?;
                if existing_kind != FROZEN_POLICY_KIND
                    || forge_work::canonical::canonical_json(&existing_spec)
                        != forge_work::canonical::canonical_json(snapshot)
                {
                    return Err(to_work_err(KernelError::Conflict(format!(
                        "frozen policy digest `{digest}` conflicts with existing content"
                    ))));
                }
            }
            frozen_digest = Some(digest.to_string());
        }
    }

    let boundary = if is_external {
        VisibilityBoundary::External
    } else {
        VisibilityBoundary::Internal
    };
    let (cmd, artifact, wakeup) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id,
        owner_id: store.owner.clone(),
        project_alias: request.project_alias.clone(),
        title: title.to_string(),
        base_revision: request.base_revision.clone(),
        mode: request.mode.clone(),
        agent_profile: request.agent_profile.clone(),
        task_kind: request.task_kind.clone(),
        recipe_digest: request.recipe_digest.clone(),
        policy_digest: frozen_digest,
        prompt: request.prompt.clone(),
        acceptance_criteria: request.acceptance_criteria.clone(),
        defect: defect.clone(),
        actor_id: request.actor.id.clone(),
        idempotency_key: request.idempotency_key.clone(),
        visibility_boundary: boundary,
    })
    .map_err(to_work_err)?;

    PgKernelStore::execute_in_tx(
        tx,
        &store.owner,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Start {
            command: cmd,
            artifact,
            wakeup: Some(wakeup),
            now_unix_ms: now_ms(),
        },
    )
    .map(|_| ())
    .map_err(to_work_err)
}

/// Same-transaction dual-write on `WorkAdmissionPort::resume`.
pub(crate) fn on_resume(
    tx: &mut Tx<'_, '_>,
    store: &PgWorkStore,
    request: &ResumeRequest,
    mode: &str,
    coding_event_id: Uuid,
) -> Result<(), forge_work::WorkError> {
    if !store.kernel_dual_write {
        return Ok(());
    }
    let ts = now_ms();
    let head = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id: request.task_id,
            owner_id: &store.owner,
            project_alias: &request.project_alias,
            mode,
            agent_profile: &request.agent_profile,
            base_revision: None,
            actor_id: &request.actor.id,
            visibility_boundary: store_visibility_boundary(store, &request.agent_profile),
        },
        ts,
    )
    .map_err(to_work_err)?;
    let (cmd, wakeup) = build_coding_resume(
        request.task_id,
        coding_event_id,
        mode,
        &request.agent_profile,
        &request.actor.id,
        &request.idempotency_key,
        Some(&request.note),
    )
    .map_err(to_work_err)?;

    PgKernelStore::execute_in_tx(
        tx,
        &store.owner,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Transition {
            correlation_id: request.task_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command: cmd,
            artifact: None,
            wakeup: Some(wakeup),
            now_unix_ms: ts,
        },
    )
    .map(|_| ())
    .map_err(to_work_err)
}

/// Same-transaction dual-write on `WorkAdmissionPort::cancel`.
pub(crate) fn on_cancel(
    tx: &mut Tx<'_, '_>,
    store: &PgWorkStore,
    request: &CancelRequest,
    mode: &str,
    agent_profile: &str,
    reason: &str,
    coding_event_id: Uuid,
) -> Result<(), forge_work::WorkError> {
    if !store.kernel_dual_write {
        return Ok(());
    }
    let ts = now_ms();
    let head = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id: request.task_id,
            owner_id: &store.owner,
            project_alias: &request.project_alias,
            mode,
            agent_profile,
            base_revision: None,
            actor_id: &request.actor.id,
            visibility_boundary: store_visibility_boundary(store, agent_profile),
        },
        ts,
    )
    .map_err(to_work_err)?;
    if head.status.is_terminal() {
        return Ok(());
    }
    let cmd = build_coding_cancel(
        coding_event_id,
        &request.actor.id,
        &request.idempotency_key,
        reason,
    );
    PgKernelStore::execute_in_tx(
        tx,
        &store.owner,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Transition {
            correlation_id: request.task_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command: cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: ts,
        },
    )
    .map(|_| ())
    .map_err(to_work_err)
}

/// Same-transaction dual-write on `WorkAdmissionPort::accept`.
pub(crate) fn on_accept(
    tx: &mut Tx<'_, '_>,
    store: &PgWorkStore,
    request: &AcceptRequest,
    mode: &str,
    agent_profile: &str,
    result_sha256: Option<String>,
    coding_event_id: Uuid,
) -> Result<(), forge_work::WorkError> {
    if !store.kernel_dual_write {
        return Ok(());
    }
    let ts = now_ms();
    let head = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id: request.task_id,
            owner_id: &store.owner,
            project_alias: &request.project_alias,
            mode,
            agent_profile,
            base_revision: None,
            actor_id: &request.actor.id,
            visibility_boundary: store_visibility_boundary(store, agent_profile),
        },
        ts,
    )
    .map_err(to_work_err)?;
    if head.status == OrchestrationStatus::Succeeded {
        return Ok(());
    }
    let cmd = build_coding_accept(
        coding_event_id,
        &request.actor.id,
        &request.idempotency_key,
        &request.review_note,
        result_sha256,
    );
    PgKernelStore::execute_in_tx(
        tx,
        &store.owner,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Transition {
            correlation_id: request.task_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command: cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: ts,
        },
    )
    .map(|_| ())
    .map_err(to_work_err)
}

/// Same-transaction dual-write on `WorkDecisionPort::review_decide`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn on_review_decide(
    tx: &mut Tx<'_, '_>,
    store: &PgWorkStore,
    request: &ReviewDecideRequest,
    mode: &str,
    task_agent_profile: &str,
    coding_event_id: Uuid,
    retry_review_id: Option<Uuid>,
    repair_task_id: Option<Uuid>,
) -> Result<(), forge_work::WorkError> {
    if !store.kernel_dual_write {
        return Ok(());
    }
    let ts = now_ms();
    let seed_profile = if task_agent_profile.trim().is_empty() {
        "codex"
    } else {
        task_agent_profile
    };
    let profile = request
        .agent_profile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(seed_profile);
    let head = ensure_coding_head_tx(
        tx,
        SeedSpec {
            task_id: request.task_id,
            owner_id: &store.owner,
            project_alias: &request.project_alias,
            mode,
            agent_profile: seed_profile,
            base_revision: None,
            actor_id: &request.actor.id,
            visibility_boundary: store_visibility_boundary(store, seed_profile),
        },
        ts,
    )
    .map_err(to_work_err)?;

    let repair_target = if request.decision == ReviewDecision::Repair {
        let target_task_id = repair_task_id.unwrap_or(request.task_id);
        let sql = if target_task_id == request.task_id {
            "SELECT event_id FROM forge_agent.coding_events \
              WHERE owner_id = $1 AND project_alias = $2 AND task_id = $3 \
                AND event_kind = 'resumed' \
              ORDER BY sequence DESC LIMIT 1"
        } else {
            "SELECT event_id FROM forge_agent.coding_events \
              WHERE owner_id = $1 AND project_alias = $2 AND task_id = $3 \
                AND event_kind = 'queued' AND sequence = 1 \
              LIMIT 1"
        };
        let rows = tx
            .query_rows(
                sql,
                &[&store.owner, &request.project_alias, &target_task_id],
            )
            .map_err(map_adapter_err)
            .map_err(to_work_err)?;
        let dispatch_event_id: Uuid = rows
            .first()
            .ok_or_else(|| forge_work::WorkError::store("repair dispatch event missing"))?
            .try_get("event_id")
            .map_err(|e| forge_work::WorkError::store(e.to_string()))?;
        Some(RepairDispatchTarget {
            target_task_id,
            dispatch_event_id,
        })
    } else {
        None
    };

    let plan = build_parent_review_decision(ParentReviewDecisionSpec {
        task_id: request.task_id,
        review_id: request.review_id,
        coding_event_id,
        owner_id: &store.owner,
        project_alias: &request.project_alias,
        decision: request.decision,
        agent_profile: profile,
        note: &request.note,
        actor_id: &request.actor.id,
        idempotency_key: &request.idempotency_key,
        retry_review_id,
        repair_target,
        visibility_boundary: head.visibility_boundary,
    })
    .map_err(to_work_err)?;

    if let Some((child_cmd, child_wakeup)) = plan.repair_child {
        if !head.status.is_terminal() {
            PgKernelStore::execute_in_tx(
                tx,
                &store.owner,
                VisibilityBoundary::Internal,
                KernelStoreRequest::Transition {
                    correlation_id: request.task_id,
                    expected_version: head.version,
                    expected_last_seq: head.last_seq,
                    command: plan.parent_transition,
                    artifact: None,
                    wakeup: None,
                    now_unix_ms: ts,
                },
            )
            .map_err(to_work_err)?;
        }
        PgKernelStore::execute_in_tx(
            tx,
            &store.owner,
            VisibilityBoundary::Internal,
            KernelStoreRequest::Start {
                command: child_cmd,
                artifact: None,
                wakeup: Some(child_wakeup),
                now_unix_ms: ts,
            },
        )
        .map_err(to_work_err)?;
        return Ok(());
    }

    PgKernelStore::execute_in_tx(
        tx,
        &store.owner,
        VisibilityBoundary::Internal,
        KernelStoreRequest::Transition {
            correlation_id: request.task_id,
            expected_version: head.version,
            expected_last_seq: head.last_seq,
            command: plan.parent_transition,
            artifact: None,
            wakeup: plan.parent_wakeup,
            now_unix_ms: ts,
        },
    )
    .map_err(to_work_err)?;

    if let Some(child_cmd) = plan.retry_review_child {
        PgKernelStore::execute_in_tx(
            tx,
            &store.owner,
            VisibilityBoundary::Internal,
            KernelStoreRequest::Start {
                command: child_cmd,
                artifact: None,
                wakeup: None,
                now_unix_ms: ts,
            },
        )
        .map_err(to_work_err)?;
    }
    Ok(())
}
