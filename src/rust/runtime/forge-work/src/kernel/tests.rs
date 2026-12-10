//! Offline unit tests for pure FSM evaluation, strict payload codecs, and `MemoryKernelStore`.

use super::{
    ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    MemoryKernelStore, NodeRole, OrchestrationStatus, OutboxWakeup, StartOrchestrationCommand,
    SubEventPayload, TransitionAction, TransitionCommand, UsageMetrics, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

fn sample_start(
    correlation_id: Uuid,
    boundary: VisibilityBoundary,
    queue: Option<&str>,
) -> StartOrchestrationCommand {
    StartOrchestrationCommand {
        correlation_id,
        parent_correlation_id: None,
        sub_event_id: Uuid::new_v4(),
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        lifecycle_kind: LifecycleKind::CodingTask,
        visibility_boundary: boundary,
        initial_stage: "implement".into(),
        initial_queue: queue.map(str::to_string),
        policy_digest: None,
        overview: json!({"branch": "feature/codex"}),
        node_name: "task_admitted".into(),
        actor_id: "operator".into(),
        idempotency_key: "start-1".into(),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        title: "Consolidate workflow schema onto forge_kernel".into(),
        base_revision: Some("bbe38878481c3e21ba4aeae495801dcdcff35ab5".into()),
        metadata: BTreeMap::from([("agent".into(), "codex".into())]),
    }
}

#[test]
fn strict_payload_codec_round_trips_all_variants_and_rejects_unknown_fields() {
    let token = Uuid::new_v4();
    let payloads = vec![
        SubEventPayload::LifecycleStarted {
            title: "Build kernel".into(),
            base_revision: Some("abc".into()),
            initial_queue: Some("codex:implement".into()),
            metadata: BTreeMap::from([("tier".into(), "1".into())]),
        },
        SubEventPayload::StageQueued {
            stage: "review".into(),
            queue: "agy:review".into(),
            reason: Some("ready".into()),
        },
        SubEventPayload::StageLeased {
            stage: "implement".into(),
            queue: "codex:implement".into(),
            holder: "worker-1".into(),
            lease_token: token,
            lease_ttl_secs: 300,
        },
        SubEventPayload::StageCheckpoint {
            stage: "implement".into(),
            lease_token: token,
            step_index: 2,
            summary: "tests green".into(),
        },
        SubEventPayload::ReviewVerdict {
            stage: "review".into(),
            lease_token: token,
            approved: true,
            findings_count: 0,
            next_queue: Some("ci:verify".into()),
            summary: "LGTM".into(),
        },
        SubEventPayload::StageBlocked {
            stage: "implement".into(),
            blocker_code: "quota_blocked".into(),
            detail: "rate limited".into(),
        },
        SubEventPayload::LifecycleSucceeded {
            final_stage: "publish".into(),
            result_revision: Some("def".into()),
            summary: "merged".into(),
            usage: Some(UsageMetrics {
                input_tokens: 1200,
                output_tokens: 450,
                latency_ms: 3200,
                model: "codex".into(),
            }),
        },
        SubEventPayload::LifecycleFailed {
            final_stage: "verify".into(),
            error_code: "gate_failed".into(),
            detail: "1 test failed".into(),
            usage: None,
        },
        SubEventPayload::LifecycleCancelled {
            final_stage: "implement".into(),
            reason: "operator cancelled".into(),
        },
        SubEventPayload::LifecycleEscalated {
            final_stage: "review".into(),
            cause_code: "retry_exhausted".into(),
            reason: "3 rounds without convergence".into(),
        },
    ];

    for p in payloads {
        let encoded = p.to_json_value();
        let decoded = SubEventPayload::from_json_value(p.node_kind(), &encoded).unwrap();
        assert_eq!(decoded, p);
    }

    let bad = json!({
        "final_stage": "implement",
        "reason": "cancelled",
        "unexpected_extra": true
    });
    assert!(matches!(
        SubEventPayload::from_json_value("lifecycle.cancelled", &bad),
        Err(KernelError::PayloadCodec(_))
    ));
}

#[test]
fn memory_kernel_store_runs_full_lifecycle_idempotency_cas_and_lease_recovery() {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let corr_id = Uuid::new_v4();
    let t0 = 1_796_850_000_000i64;

    let start_cmd = sample_start(corr_id, VisibilityBoundary::Internal, Some("codex:implement"));
    let wakeup = OutboxWakeup {
        stream_name: "FORGE_TASKS".into(),
        subject: "forge.tasks.codex".into(),
        payload: json!({"correlation_id": corr_id.to_string()}),
    };
    let KernelStoreResponse::Committed(started) = store
        .execute(KernelStoreRequest::Start {
            command: start_cmd.clone(),
            artifact: None,
            wakeup: Some(wakeup),
            now_unix_ms: t0,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert!(!started.replayed);
    assert_eq!(started.head.version, 1);
    assert_eq!(started.event.seq, 1);
    assert_eq!(started.event.node_role, NodeRole::Starting);

    // Idempotent replay of Start returns replayed=true without bumping version/seq.
    let KernelStoreResponse::Committed(replay_start) = store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 50,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert!(replay_start.replayed);
    assert_eq!(replay_start.head.version, 1);

    // Worker 1 claims the queued stage; lease expires after 60s.
    let lease_1 = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(claimed_1)) = store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "codex:implement".into(),
            holder: "codex-worker-1".into(),
            lease_token: lease_1,
            sub_event_id: Uuid::new_v4(),
            node_name: "claim_implement_1".into(),
            idempotency_key: "claim-1".into(),
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 1_000,
        }))
        .unwrap()
    else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(claimed_1.head.status, OrchestrationStatus::Leased);
    assert_eq!(claimed_1.head.version, 2);

    // Before expiry, no second worker can claim the queue.
    let KernelStoreResponse::Claimed(none_yet) = store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "codex:implement".into(),
            holder: "codex-worker-2".into(),
            lease_token: Uuid::new_v4(),
            sub_event_id: Uuid::new_v4(),
            node_name: "claim_implement_early".into(),
            idempotency_key: "claim-early".into(),
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 30_000,
        }))
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert!(none_yet.is_none());

    // After 60s lease expiry, Worker 2 takes over cleanly with a rotated lease_token.
    let lease_2 = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(claimed_2)) = store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "codex:implement".into(),
            holder: "codex-worker-2".into(),
            lease_token: lease_2,
            sub_event_id: Uuid::new_v4(),
            node_name: "claim_implement_2".into(),
            idempotency_key: "claim-2".into(),
            lease_ttl_secs: 120,
            now_unix_ms: t0 + 62_000,
        }))
        .unwrap()
    else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(claimed_2.head.version, 3);
    assert_eq!(claimed_2.head.lease_token, Some(lease_2));

    // Stale lease_1 or stale expected_version fails closed with Conflict.
    let stale_attempt = store.execute(KernelStoreRequest::Transition {
        correlation_id: corr_id,
        expected_version: 2,
        expected_last_seq: 2,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "stale_checkpoint".into(),
            actor_id: "codex-worker-1".into(),
            idempotency_key: "stale-cp".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::RecordCheckpoint {
                lease_token: lease_1,
                step_index: 1,
                summary: "late write".into(),
                overview_patch: None,
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 63_000,
    });
    assert!(matches!(stale_attempt, Err(KernelError::Conflict(_))));

    // Worker 2 completes the lifecycle with an attached diff artifact and usage metrics.
    let diff_blob =
        ArtifactBlob::from_bytes("text/x-diff", b"diff --git a/foo.rs b/foo.rs\n".to_vec())
            .unwrap();
    let finish_cmd = TransitionCommand {
        sub_event_id: Uuid::new_v4(),
        node_name: "implement_finished".into(),
        actor_id: "codex-worker-2".into(),
        idempotency_key: "finish-1".into(),
        causation_ids: vec![claimed_2.event.sub_event_id],
        artifact_sha256: Some(diff_blob.sha256.clone()),
        action: TransitionAction::CompleteSucceeded {
            lease_token: Some(lease_2),
            final_stage: "implement".into(),
            result_revision: Some("1234567890abcdef1234567890abcdef12345678".into()),
            summary: "All tests passed".into(),
            usage: Some(UsageMetrics {
                input_tokens: 4000,
                output_tokens: 900,
                latency_ms: 7500,
                model: "gpt-5-codex".into(),
            }),
        },
    };
    let KernelStoreResponse::Committed(done) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: 3,
            expected_last_seq: 3,
            command: finish_cmd,
            artifact: Some(diff_blob.clone()),
            wakeup: None,
            now_unix_ms: t0 + 70_000,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert_eq!(done.head.status, OrchestrationStatus::Succeeded);
    assert_eq!(done.head.assigned_queue, None);
    assert_eq!(done.event.node_role, NodeRole::Terminal);

    // Primary access pattern: load ordered timeline for correlation_id.
    let KernelStoreResponse::Timeline { head, events } = store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected Timeline");
    };
    assert_eq!(head.version, 4);
    assert_eq!(events.len(), 4);
    assert_eq!(
        events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(events[0].node_role, NodeRole::Starting);
    assert_eq!(events[1].node_role, NodeRole::Stage);
    assert_eq!(events[2].node_role, NodeRole::Stage);
    assert_eq!(events[3].node_role, NodeRole::Terminal);

    // Outbox reserve -> confirm -> prune leaves sub_events completely intact.
    let relay = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(batch) = store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: relay,
            limit: 10,
            lease_ttl_secs: 30,
            now_unix_ms: t0 + 71_000,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(batch.len(), 1);
    store
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session: relay,
            outbox_seqs: vec![batch[0].outbox_seq],
            now_unix_ms: t0 + 71_500,
        })
        .unwrap();
    let KernelStoreResponse::OutboxPruned { pruned_count } = store
        .execute(KernelStoreRequest::PruneOutbox { limit: 10 })
        .unwrap()
    else {
        panic!("expected OutboxPruned");
    };
    assert_eq!(pruned_count, 1);
}

#[test]
fn external_boundary_view_cannot_observe_claim_or_mutate_internal_orchestrations() {
    let internal = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let external = internal.with_boundary(VisibilityBoundary::External);

    let int_id = Uuid::new_v4();
    let ext_id = Uuid::new_v4();
    internal
        .execute(KernelStoreRequest::Start {
            command: sample_start(int_id, VisibilityBoundary::Internal, Some("shared:queue")),
            artifact: None,
            wakeup: None,
            now_unix_ms: 1_000,
        })
        .unwrap();
    external
        .execute(KernelStoreRequest::Start {
            command: sample_start(ext_id, VisibilityBoundary::External, Some("shared:queue")),
            artifact: None,
            wakeup: None,
            now_unix_ms: 2_000,
        })
        .unwrap();

    // External caller cannot load internal timeline or start an internal orchestration.
    assert!(matches!(
        external.execute(KernelStoreRequest::LoadTimeline {
            correlation_id: int_id,
            after_seq: 0,
        }),
        Err(KernelError::NotFound(_))
    ));
    assert!(matches!(
        external.execute(KernelStoreRequest::Start {
            command: sample_start(Uuid::new_v4(), VisibilityBoundary::Internal, None),
            artifact: None,
            wakeup: None,
            now_unix_ms: 3_000,
        }),
        Err(KernelError::Unauthorized(_))
    ));

    // External claim on `shared:queue` skips the older internal orchestration and claims `ext_id`.
    let KernelStoreResponse::Claimed(Some(claimed)) = external
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "shared:queue".into(),
            holder: "ext-worker".into(),
            lease_token: Uuid::new_v4(),
            sub_event_id: Uuid::new_v4(),
            node_name: "ext_claim".into(),
            idempotency_key: "ext-claim-1".into(),
            lease_ttl_secs: 60,
            now_unix_ms: 4_000,
        }))
        .unwrap()
    else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(claimed.head.correlation_id, ext_id);
}
