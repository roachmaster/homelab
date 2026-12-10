//! Slice 2B `PgKernelStore` and `PgKernelOutbox` dual-write parity and timeline verifier
//! (`rc_kernel_verifier`) for `DbTestDriver` and `ConsumerDoubleHarness`.
//!
//! Validates parent `CodingTask` and child `PeerReview` timelines, monotonic `1..=last_seq`
//! sub-event chains, `version == last_seq` CAS invariants, frozen policy digests,
//! content-addressed `ArtifactBlob` SHA-256 integrity, and cross-schema status parity.

use crate::boot::rc_consumer_harness::ReviewStepReceipt;
use crate::boot::rc_db_driver::{RcSmokeTarget, TaskDbSnapshot};
use crate::{Claim, PgKernelStore, PgSession};
use forge_core::io_client::IoClient;
use forge_work::canonical::sha256_hex;
use forge_work::kernel::{
    KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind, NodeRole,
    OrchestrationHead, OrchestrationStatus, SubEventPayload, SubEventRecord, VisibilityBoundary,
    PUBLICATION_MERGE_QUEUE, REVIEW_QUEUE_NAME,
};
use serde_json::Value;
use std::collections::BTreeSet;
use uuid::Uuid;

/// Receipt returned by `DbTestDriver::pump_dual_task_outbox` mirroring `forge-event-relay`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DualOutboxReceipt {
    pub kernel_published: usize,
    pub legacy_published: usize,
    pub kernel_pruned: usize,
    pub legacy_pruned: usize,
}

/// Concise projection of a `forge_kernel.sub_events` row for lineage assertions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelEventSummary {
    pub seq: i64,
    pub sub_event_id: Uuid,
    pub node_role: NodeRole,
    pub node_kind: String,
    pub node_name: String,
    pub causation_ids: Vec<Uuid>,
    pub artifact_sha256: Option<String>,
    pub payload: SubEventPayload,
}

impl From<SubEventRecord> for KernelEventSummary {
    fn from(rec: SubEventRecord) -> Self {
        Self {
            seq: rec.seq,
            sub_event_id: rec.sub_event_id,
            node_role: rec.node_role,
            node_kind: rec.node_kind,
            node_name: rec.node_name,
            causation_ids: rec.causation_ids,
            artifact_sha256: rec.artifact_sha256,
            payload: rec.payload,
        }
    }
}

/// Full child orchestration head and timeline attached to a parent `CodingTask`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildKernelSnapshot {
    pub head: OrchestrationHead,
    pub events: Vec<KernelEventSummary>,
}

/// Verified parent/child `forge_kernel` lineage, artifact digests, and outbox hygiene state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelLineageSnapshot {
    pub head: OrchestrationHead,
    pub events: Vec<KernelEventSummary>,
    pub children: Vec<ChildKernelSnapshot>,
    pub verified_artifact_shas: Vec<String>,
    pub unpruned_kernel_outbox_rows: i64,
}

fn validate_monotonic_timeline(
    head: &OrchestrationHead,
    events: &[KernelEventSummary],
) -> Result<(), String> {
    if head.version != head.last_seq {
        return Err(format!(
            "orchestration {} version ({}) != last_seq ({})",
            head.correlation_id, head.version, head.last_seq
        ));
    }
    if events.len() as i64 != head.last_seq {
        return Err(format!(
            "orchestration {} event count ({}) != last_seq ({})",
            head.correlation_id,
            events.len(),
            head.last_seq
        ));
    }
    let Some(first) = events.first() else {
        return Err(format!(
            "orchestration {} has 0 events",
            head.correlation_id
        ));
    };
    if first.node_role != NodeRole::Starting {
        return Err(format!(
            "orchestration {} seq=1 role {:?} != Starting",
            head.correlation_id, first.node_role
        ));
    }
    for (idx, ev) in events.iter().enumerate() {
        let expected_seq = (idx as i64) + 1;
        if ev.seq != expected_seq {
            return Err(format!(
                "orchestration {} non-monotonic seq {} (expected {expected_seq})",
                head.correlation_id, ev.seq
            ));
        }
    }
    if head.status.is_terminal() {
        let last = events.last().unwrap();
        if last.node_role != NodeRole::Terminal {
            return Err(format!(
                "terminal orchestration {} ({:?}) lacks Terminal tail event (found {:?})",
                head.correlation_id, head.status, last.node_role
            ));
        }
    }
    Ok(())
}

/// Store-neutral lineage loader and content-addressed `ArtifactBlob` SHA-256 verifier.
pub fn inspect_lineage_from_store<S>(
    store: &S,
    task_id: Uuid,
    unpruned_kernel_outbox_rows: i64,
) -> Result<KernelLineageSnapshot, String>
where
    S: IoClient<Request = KernelStoreRequest, Response = KernelStoreResponse, Error = KernelError>,
{
    let KernelStoreResponse::Timeline { head, events } = store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: task_id,
            after_seq: 0,
        })
        .map_err(|e| format!("LoadTimeline({task_id}): {e}"))?
    else {
        return Err("expected Timeline response for parent task".into());
    };
    if head.lifecycle_kind != LifecycleKind::CodingTask {
        return Err(format!(
            "expected parent CodingTask, found {:?}",
            head.lifecycle_kind
        ));
    }
    let parent_events: Vec<KernelEventSummary> =
        events.into_iter().map(KernelEventSummary::from).collect();
    validate_monotonic_timeline(&head, &parent_events)?;

    let KernelStoreResponse::Children(child_heads) = store
        .execute(KernelStoreRequest::ListChildren {
            parent_correlation_id: task_id,
        })
        .map_err(|e| format!("ListChildren({task_id}): {e}"))?
    else {
        return Err("expected Children response".into());
    };

    let mut shas = BTreeSet::new();
    for ev in &parent_events {
        if let Some(sha) = &ev.artifact_sha256 {
            shas.insert(sha.clone());
        }
    }

    let mut children = Vec::with_capacity(child_heads.len());
    for ch in child_heads {
        if ch.parent_correlation_id != Some(task_id) {
            return Err(format!(
                "child {} parent_correlation_id {:?} != Some({task_id})",
                ch.correlation_id, ch.parent_correlation_id
            ));
        }
        let KernelStoreResponse::Timeline {
            head: full_head,
            events: ch_raw,
        } = store
            .execute(KernelStoreRequest::LoadTimeline {
                correlation_id: ch.correlation_id,
                after_seq: 0,
            })
            .map_err(|e| format!("LoadTimeline(child {}): {e}", ch.correlation_id))?
        else {
            return Err("expected child Timeline response".into());
        };
        let ch_events: Vec<KernelEventSummary> =
            ch_raw.into_iter().map(KernelEventSummary::from).collect();
        validate_monotonic_timeline(&full_head, &ch_events)?;
        for ev in &ch_events {
            if let Some(sha) = &ev.artifact_sha256 {
                shas.insert(sha.clone());
            }
        }
        children.push(ChildKernelSnapshot {
            head: full_head,
            events: ch_events,
        });
    }

    let mut verified_artifact_shas = Vec::with_capacity(shas.len());
    for sha in shas {
        let KernelStoreResponse::ArtifactLoaded(Some(blob)) = store
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: sha.clone(),
            })
            .map_err(|e| format!("LoadArtifact({sha}): {e}"))?
        else {
            return Err(format!("missing referenced kernel artifact `{sha}`"));
        };
        let actual = sha256_hex(&blob.body);
        if actual != sha || blob.sha256 != sha {
            return Err(format!(
                "kernel artifact digest mismatch: expected `{sha}`, actual `{actual}`"
            ));
        }
        verified_artifact_shas.push(sha);
    }

    Ok(KernelLineageSnapshot {
        head,
        events: parent_events,
        children,
        verified_artifact_shas,
        unpruned_kernel_outbox_rows,
    })
}

/// Load parent/child `PgKernelStore` timelines, verify artifacts and `frozen_policies`,
/// and inspect remaining `forge_kernel.outbox` rows for `task_id`.
pub fn inspect_kernel_lineage(
    target: &RcSmokeTarget,
    task_id: Uuid,
) -> Result<KernelLineageSnapshot, String> {
    let reader = PgKernelStore::new(
        target.role_config("forge_agent"),
        VisibilityBoundary::Internal,
    );
    let mut admin =
        PgSession::connect(target.role_config("postgres")).map_err(|e| e.to_string())?;
    let owner = &target.owner;
    let unpruned: i64 = admin
        .call_scalar(
            "SELECT count(*) FROM forge_kernel.outbox \
             WHERE owner_id = $1 AND correlation_id = $2",
            &[owner, &task_id],
        )
        .map_err(|e| e.to_string())?
        .unwrap_or(0);

    let lineage = inspect_lineage_from_store(&reader, task_id, unpruned)?;
    if let Some(digest) = &lineage.head.policy_digest {
        let exists = admin
            .call_bool(
                "SELECT EXISTS(SELECT 1 FROM forge_kernel.frozen_policies \
                 WHERE policy_digest = $1)",
                &[digest],
            )
            .map_err(|e| e.to_string())?;
        if !exists {
            return Err(format!(
                "missing frozen_policies row for policy_digest `{digest}`"
            ));
        }
    }
    Ok(lineage)
}

/// Assert cross-schema parity between `forge_agent` (`TaskDbSnapshot` + `coding_reviews`)
/// and `forge_kernel` (`PgKernelStore` parent `CodingTask` + child `PeerReview` timelines).
pub fn assert_dual_write_parity(
    target: &RcSmokeTarget,
    legacy: &TaskDbSnapshot,
) -> Result<KernelLineageSnapshot, String> {
    let lineage = inspect_kernel_lineage(target, legacy.task_id)?;
    let mut admin =
        PgSession::connect(target.role_config("postgres")).map_err(|e| e.to_string())?;
    let owner = &target.owner;
    let review_rows = admin
        .query_rows(
            "SELECT review_id, status FROM forge_agent.coding_reviews \
             WHERE owner_id = $1 AND task_id = $2 ORDER BY created_at ASC, review_id ASC",
            &[owner, &legacy.task_id],
        )
        .map_err(|e| e.to_string())?;

    let kernel_reviews: Vec<&ChildKernelSnapshot> = lineage
        .children
        .iter()
        .filter(|c| c.head.lifecycle_kind == LifecycleKind::PeerReview)
        .collect();
    if kernel_reviews.len() != review_rows.len() {
        return Err(format!(
            "review child count mismatch for {}: kernel={} vs coding_reviews={}",
            legacy.task_id,
            kernel_reviews.len(),
            review_rows.len()
        ));
    }

    let mut any_handoff_review = false;
    for row in &review_rows {
        let rev_id: Uuid = row.try_get("review_id").map_err(|e| e.to_string())?;
        let rev_status: String = row.try_get("status").map_err(|e| e.to_string())?;
        if rev_status == "handoff" {
            any_handoff_review = true;
        }
        let child = kernel_reviews
            .iter()
            .find(|c| c.head.correlation_id == rev_id)
            .ok_or_else(|| format!("missing PeerReview child `{rev_id}` in forge_kernel"))?;
        let status_ok = match rev_status.as_str() {
            "pending" => child.head.status == OrchestrationStatus::Queued,
            "checking" => child.head.status == OrchestrationStatus::Leased,
            "awaiting_review" | "approved" | "repair" | "hosted_green" => {
                child.head.status == OrchestrationStatus::Succeeded
            }
            "handoff" => matches!(
                child.head.status,
                OrchestrationStatus::Escalated | OrchestrationStatus::Succeeded
            ),
            "cancelled" => child.head.status == OrchestrationStatus::Cancelled,
            "needs_reconcile" => child.head.status == OrchestrationStatus::Failed,
            _ => false,
        };
        if !status_ok {
            return Err(format!(
                "PeerReview {rev_id} status mismatch: coding_reviews=`{rev_status}` vs kernel={:?}",
                child.head.status
            ));
        }
    }

    let parent_ok = match legacy.status.as_str() {
        "queued" => lineage.head.status == OrchestrationStatus::Queued,
        "running" => {
            lineage.head.status == OrchestrationStatus::Leased && lineage.head.lease_token.is_some()
        }
        "cancel_requested" | "cancelled" => lineage.head.status == OrchestrationStatus::Cancelled,
        "awaiting_review" => {
            if legacy.publication_rows > 0 {
                lineage.head.status == OrchestrationStatus::Queued
                    && lineage.head.assigned_queue.as_deref() == Some(PUBLICATION_MERGE_QUEUE)
            } else if any_handoff_review && lineage.head.status == OrchestrationStatus::Escalated {
                true
            } else {
                lineage.head.status == OrchestrationStatus::Blocked
            }
        }
        "completed" => lineage.head.status == OrchestrationStatus::Succeeded,
        "failed" => lineage.head.status == OrchestrationStatus::Failed,
        _ => false,
    };
    if !parent_ok {
        return Err(format!(
            "CodingTask {} parity mismatch: legacy=`{}` (pubs={}) vs kernel={:?} (queue={:?})",
            legacy.task_id,
            legacy.status,
            legacy.publication_rows,
            lineage.head.status,
            lineage.head.assigned_queue
        ));
    }

    Ok(lineage)
}

pub(crate) fn tenant_kernel_fingerprint(target: &RcSmokeTarget) -> Result<(i64, i64, i64), String> {
    let mut admin =
        PgSession::connect(target.role_config("postgres")).map_err(|e| e.to_string())?;
    let owner = &target.owner;
    let rows = admin
        .query_rows(
            "SELECT count(*) AS cnt, \
                    coalesce(sum(version), 0)::bigint AS vsum, \
                    coalesce(sum(last_seq), 0)::bigint AS ssum \
               FROM forge_kernel.orchestrations WHERE owner_id = $1",
            &[owner],
        )
        .map_err(|e| e.to_string())?;
    let row = rows
        .first()
        .ok_or_else(|| "missing fingerprint row".to_string())?;
    Ok((
        row.try_get("cnt").map_err(|e| e.to_string())?,
        row.try_get("vsum").map_err(|e| e.to_string())?,
        row.try_get("ssum").map_err(|e| e.to_string())?,
    ))
}

pub(crate) fn assert_claimed_lease(target: &RcSmokeTarget, claim: &Claim) -> Result<(), String> {
    let task_id = Uuid::parse_str(&claim.task_id).map_err(|e| e.to_string())?;
    let lineage = inspect_kernel_lineage(target, task_id)?;
    if lineage.head.status != OrchestrationStatus::Leased
        || lineage.head.lease_token != Some(claim.attempt_token)
    {
        return Err(format!(
            "expected Leased head with token {}, observed {:?} ({:?})",
            claim.attempt_token, lineage.head.status, lineage.head.lease_token
        ));
    }
    Ok(())
}

pub(crate) fn assert_worker_published(
    target: &RcSmokeTarget,
    claim: &Claim,
    review_id: Option<Uuid>,
) -> Result<(), String> {
    let task_id = Uuid::parse_str(&claim.task_id).map_err(|e| e.to_string())?;
    let lineage = inspect_kernel_lineage(target, task_id)?;
    if lineage.head.status != OrchestrationStatus::Blocked {
        return Err(format!(
            "expected Blocked CodingTask after awaiting_review publish, got {:?}",
            lineage.head.status
        ));
    }
    let ckpts = lineage
        .events
        .iter()
        .filter(|e| e.node_name == "coding.checkpoint")
        .count();
    if ckpts < 2 {
        return Err(format!(
            "expected >= 2 coding.checkpoint events, found {ckpts}"
        ));
    }
    let tail = lineage.events.last().ok_or("empty parent events")?;
    if tail.node_name != "coding.awaiting_review" || tail.artifact_sha256.is_none() {
        return Err(format!(
            "expected coding.awaiting_review tail with manifest artifact, got {}",
            tail.node_name
        ));
    }
    if let Some(rev_id) = review_id {
        let child = lineage
            .children
            .iter()
            .find(|c| c.head.correlation_id == rev_id)
            .ok_or_else(|| format!("missing queued PeerReview child `{rev_id}`"))?;
        if child.head.status != OrchestrationStatus::Queued
            || child.head.assigned_queue.as_deref() != Some(REVIEW_QUEUE_NAME)
        {
            return Err(format!(
                "unexpected queued PeerReview child state: {:?} on {:?}",
                child.head.status, child.head.assigned_queue
            ));
        }
    }
    Ok(())
}

pub(crate) fn assert_review_finished(
    target: &RcSmokeTarget,
    receipt: &ReviewStepReceipt,
    expected_findings: &[Value],
) -> Result<(), String> {
    let reader = PgKernelStore::new(
        target.role_config("forge_agent"),
        VisibilityBoundary::Internal,
    );
    let lineage = inspect_lineage_from_store(&reader, receipt.task_id, 0)?;
    let child = lineage
        .children
        .iter()
        .find(|c| c.head.correlation_id == receipt.review_id)
        .ok_or_else(|| format!("missing finished PeerReview `{}`", receipt.review_id))?;
    let names: Vec<&str> = child.events.iter().map(|e| e.node_name.as_str()).collect();
    if names.len() < 4
        || names[0] != "review.queued"
        || !names.contains(&"review.claimed")
        || !names.contains(&"review.verdict")
        || *names.last().unwrap() != "review.completed"
    {
        return Err(format!("unexpected PeerReview node chain: {names:?}"));
    }
    let verdict = child
        .events
        .iter()
        .rfind(|e| e.node_name == "review.verdict")
        .unwrap();
    if !expected_findings.is_empty() {
        let sha = verdict
            .artifact_sha256
            .as_ref()
            .ok_or("missing findings artifact_sha256 on review.verdict")?;
        let KernelStoreResponse::ArtifactLoaded(Some(blob)) = reader
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: sha.clone(),
            })
            .map_err(|e| e.to_string())?
        else {
            return Err("failed to load review findings artifact".into());
        };
        let parsed: Value = serde_json::from_slice(&blob.body).map_err(|e| e.to_string())?;
        let arr = parsed.as_array().ok_or("findings blob is not JSON array")?;
        if arr.len() != expected_findings.len() {
            return Err(format!(
                "findings artifact count {} != expected {}",
                arr.len(),
                expected_findings.len()
            ));
        }
    }
    Ok(())
}

pub(crate) fn assert_cancelled_settled(
    target: &RcSmokeTarget,
    claim: &Claim,
) -> Result<(), String> {
    let task_id = Uuid::parse_str(&claim.task_id).map_err(|e| e.to_string())?;
    let lineage = inspect_kernel_lineage(target, task_id)?;
    if lineage.head.status != OrchestrationStatus::Cancelled {
        return Err(format!(
            "expected Cancelled CodingTask after stop settlement, got {:?}",
            lineage.head.status
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot::rc_memory_broker::MemoryBrokerDouble;
    use crate::io_client::task_notification::DeliveryReply;
    use crate::io_client::task_notification::TaskPull;
    use forge_work::decision_requests::ReviewDecision;
    use forge_work::event_delivery::{
        DeliveryEvent, DeliveryKind, OutboxRelay, DELIVERY_SCHEMA_VERSION,
    };
    use forge_work::kernel::{
        build_coding_claim_spec, build_coding_publish, build_coding_start,
        build_parent_review_decision, build_review_claim_spec, build_review_finish,
        build_review_start, CodingPublishSpec, CodingStartSpec, KernelOutboxAdapter,
        MemoryKernelStore, ParentReviewDecisionSpec, ReviewFinishSpec, ReviewStartSpec,
    };
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn slice2b_verifier_validates_dual_outbox_dedup_hosted_requeue_retry_and_artifacts_offline() {
        let store = MemoryKernelStore::new("rc-offline", VisibilityBoundary::Internal);
        let broker = MemoryBrokerDouble::new(2, Vec::new(), Vec::new());
        let task_id = Uuid::new_v4();
        let submit_ev = Uuid::new_v4();
        let t0 = 1_797_000_000_000i64;

        let (start_cmd, start_blob, wakeup) = build_coding_start(CodingStartSpec {
            task_id,
            coding_event_id: submit_ev,
            owner_id: "rc-offline".into(),
            project_alias: "homelab".into(),
            title: "Slice 2B offline parity test".into(),
            base_revision: "d".repeat(40),
            mode: "implement".into(),
            agent_profile: "grok-primary".into(),
            task_kind: "coding".into(),
            recipe_digest: "a".repeat(64),
            policy_digest: None,
            prompt: "Verify dual-relay dedup and child review lineage".into(),
            acceptance_criteria: "Zero drift".into(),
            defect: None,
            actor_id: "rc-driver".into(),
            idempotency_key: "s2b-submit-1".into(),
            visibility_boundary: VisibilityBoundary::Internal,
        })
        .unwrap();
        store
            .execute(KernelStoreRequest::Start {
                command: start_cmd,
                artifact: start_blob,
                wakeup: Some(wakeup),
                now_unix_ms: t0,
            })
            .unwrap();

        // Pump KernelOutboxAdapter AND simulate legacy outbox publishing identical submit_ev:
        // MemoryBrokerDouble must deduplicate onto sequence 1 (single worker pull).
        let kernel_outbox = KernelOutboxAdapter::new(store.clone());
        let relay = OutboxRelay::new(kernel_outbox, broker.clone());
        assert_eq!(relay.run_once(16).unwrap(), 1);
        assert_eq!(relay.prune_confirmed(16).unwrap(), 1);
        let legacy_dup = broker
            .execute(DeliveryEvent {
                schema_version: DELIVERY_SCHEMA_VERSION,
                event_id: submit_ev,
                kind: DeliveryKind::TaskDispatch {
                    task_id,
                    profile: "grok-primary".into(),
                },
            })
            .unwrap();
        assert_eq!(
            legacy_dup.sequence, 1,
            "dual-outbox Submit must deduplicate"
        );
        let pulled = broker
            .pull("grok-primary", Duration::from_millis(10))
            .unwrap();
        assert!(pulled.is_some());
        pulled.unwrap().execute(DeliveryReply::Acknowledge).unwrap();
        assert!(broker
            .pull("grok-primary", Duration::from_millis(10))
            .unwrap()
            .is_none());

        // Claim + publish parent CodingTask -> spawn PeerReview -> waiting_hosted -> hosted_green.
        let att_id = Uuid::new_v4();
        let att_tok = Uuid::new_v4();
        let KernelStoreResponse::Claimed(Some(claimed)) = store
            .execute(KernelStoreRequest::ClaimById {
                correlation_id: task_id,
                spec: build_coding_claim_spec("grok-primary", "w-1", att_id, att_tok, 120, t0 + 10),
            })
            .unwrap()
        else {
            panic!("expected Claimed");
        };
        let manifest = json!({"sha256": "b".repeat(64), "byte_count": 42, "chunk_count": 1});
        let (pub_cmd, pub_blob) = build_coding_publish(CodingPublishSpec {
            sub_event_id: Uuid::new_v4(),
            attempt_id: att_id,
            attempt_token: att_tok,
            worker_id: "w-1",
            mode: "implement",
            review_required: true,
            outcome: "awaiting_review",
            summary: "candidate ready",
            failure_cause: None,
            result_revision: Some("b".repeat(64)),
            manifest_json: Some(&manifest),
            usage_json: Some(&json!({
                "input_tokens": 100,
                "output_tokens": 50,
                "model": "fixture"
            })),
        })
        .unwrap();
        store
            .execute(KernelStoreRequest::Transition {
                correlation_id: task_id,
                expected_version: claimed.head.version,
                expected_last_seq: claimed.head.last_seq,
                command: pub_cmd,
                artifact: pub_blob,
                wakeup: None,
                now_unix_ms: t0 + 20,
            })
            .unwrap();

        let rev1 = Uuid::new_v4();
        store
            .execute(KernelStoreRequest::Start {
                command: build_review_start(ReviewStartSpec {
                    review_id: rev1,
                    task_id,
                    sub_event_id: Uuid::new_v4(),
                    owner_id: "rc-offline".into(),
                    project_alias: "homelab".into(),
                    phase: "hosted".into(),
                    base_revision: Some("d".repeat(40)),
                    attempt_id: Some(att_id),
                    actor_id: "w-1".into(),
                    visibility_boundary: VisibilityBoundary::Internal,
                }),
                artifact: None,
                wakeup: None,
                now_unix_ms: t0 + 30,
            })
            .unwrap();

        // Poll 1: waiting_hosted re-queues onto review.verify without closing child.
        let rtok1 = Uuid::new_v4();
        let KernelStoreResponse::Claimed(Some(rc1)) = store
            .execute(KernelStoreRequest::ClaimById {
                correlation_id: rev1,
                spec: build_review_claim_spec("rev-w", rtok1, 60, t0 + 40),
            })
            .unwrap()
        else {
            panic!("expected review claim 1");
        };
        let (wait_cmds, _) = build_review_finish(ReviewFinishSpec {
            review_id: rev1,
            lease_token: rtok1,
            actor_id: "rev-w",
            outcome: &json!({"disposition": "awaiting_review", "summary": "CI pending"}),
            receipt_status: "waiting_hosted",
        })
        .unwrap();
        assert_eq!(wait_cmds.len(), 1);
        store
            .execute(KernelStoreRequest::Transition {
                correlation_id: rev1,
                expected_version: rc1.head.version,
                expected_last_seq: rc1.head.last_seq,
                command: wait_cmds.into_iter().next().unwrap(),
                artifact: None,
                wakeup: None,
                now_unix_ms: t0 + 50,
            })
            .unwrap();
        let mid_snap = inspect_lineage_from_store(&store, task_id, 0).unwrap();
        assert_eq!(
            mid_snap.children[0].head.status,
            OrchestrationStatus::Queued
        );
        assert_eq!(mid_snap.children[0].head.current_stage, "hosted");

        // Poll 2: handoff + RetryInfrastructure spawns 2nd child PeerReview.
        let rtok2 = Uuid::new_v4();
        let KernelStoreResponse::Claimed(Some(rc2)) = store
            .execute(KernelStoreRequest::ClaimById {
                correlation_id: rev1,
                spec: build_review_claim_spec("rev-w", rtok2, 60, t0 + 60),
            })
            .unwrap()
        else {
            panic!("expected review claim 2");
        };
        let (fin_cmds, fin_blob) = build_review_finish(ReviewFinishSpec {
            review_id: rev1,
            lease_token: rtok2,
            actor_id: "rev-w",
            outcome: &json!({
                "disposition": "handoff",
                "summary": "runner flake",
                "findings": [{"finding_id": "f1", "summary": "flake"}]
            }),
            receipt_status: "handoff",
        })
        .unwrap();
        let mut h = rc2.head;
        let mut blob_opt = fin_blob;
        for cmd in fin_cmds {
            let KernelStoreResponse::Committed(step) = store
                .execute(KernelStoreRequest::Transition {
                    correlation_id: rev1,
                    expected_version: h.version,
                    expected_last_seq: h.last_seq,
                    command: cmd,
                    artifact: blob_opt.take(),
                    wakeup: None,
                    now_unix_ms: t0 + 70,
                })
                .unwrap()
            else {
                panic!("commit review finish");
            };
            h = step.head;
        }
        assert_eq!(h.status, OrchestrationStatus::Escalated);

        let rev2 = Uuid::new_v4();
        let plan = build_parent_review_decision(ParentReviewDecisionSpec {
            task_id,
            review_id: rev1,
            coding_event_id: Uuid::new_v4(),
            owner_id: "rc-offline",
            project_alias: "homelab",
            decision: ReviewDecision::RetryInfrastructure,
            agent_profile: "grok-primary",
            note: "retry review after flake",
            actor_id: "operator",
            idempotency_key: "retry-1",
            retry_review_id: Some(rev2),
            repair_target: None,
            visibility_boundary: VisibilityBoundary::Internal,
        })
        .unwrap();
        let parent_now = inspect_lineage_from_store(&store, task_id, 0).unwrap();
        store
            .execute(KernelStoreRequest::Transition {
                correlation_id: task_id,
                expected_version: parent_now.head.version,
                expected_last_seq: parent_now.head.last_seq,
                command: plan.parent_transition,
                artifact: None,
                wakeup: plan.parent_wakeup,
                now_unix_ms: t0 + 80,
            })
            .unwrap();
        store
            .execute(KernelStoreRequest::Start {
                command: plan.retry_review_child.unwrap(),
                artifact: None,
                wakeup: None,
                now_unix_ms: t0 + 80,
            })
            .unwrap();

        let final_snap = inspect_lineage_from_store(&store, task_id, 0).unwrap();
        assert_eq!(final_snap.children.len(), 2);
        assert_eq!(final_snap.verified_artifact_shas.len(), 3);
    }
}
