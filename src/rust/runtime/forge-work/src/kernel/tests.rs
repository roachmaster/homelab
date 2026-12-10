//! Offline unit tests for pure FSM evaluation, strict payload codecs, and `MemoryKernelStore`.

use super::{
    evaluate_start, evaluate_transition, ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest,
    KernelStoreResponse, LifecycleKind, MemoryKernelStore, NodeRole, OrchestrationStatus,
    OutboxWakeup, StartOrchestrationCommand, SubEventPayload, TransitionAction, TransitionCommand,
    UsageMetrics, VisibilityBoundary,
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

    let start_cmd = sample_start(
        corr_id,
        VisibilityBoundary::Internal,
        Some("codex:implement"),
    );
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

#[test]
fn external_boundary_cannot_reserve_confirm_or_prune_internal_outbox_wakeups() {
    let internal = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let external = internal.with_boundary(VisibilityBoundary::External);

    let int_id = Uuid::new_v4();
    let ext_id = Uuid::new_v4();
    internal
        .execute(KernelStoreRequest::Start {
            command: sample_start(int_id, VisibilityBoundary::Internal, Some("shared:queue")),
            artifact: None,
            wakeup: Some(OutboxWakeup {
                stream_name: "FORGE_TASKS".into(),
                subject: "forge.tasks.internal".into(),
                payload: json!({"correlation_id": int_id.to_string()}),
            }),
            now_unix_ms: 1_000,
        })
        .unwrap();
    external
        .execute(KernelStoreRequest::Start {
            command: sample_start(ext_id, VisibilityBoundary::External, Some("shared:queue")),
            artifact: None,
            wakeup: Some(OutboxWakeup {
                stream_name: "FORGE_TASKS".into(),
                subject: "forge.tasks.external".into(),
                payload: json!({"correlation_id": ext_id.to_string()}),
            }),
            now_unix_ms: 2_000,
        })
        .unwrap();

    // Finding 1: External boundary must only reserve External outbox wakeups.
    let ext_relay = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(ext_batch) = external
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: ext_relay,
            limit: 10,
            lease_ttl_secs: 30,
            now_unix_ms: 3_000,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(
        ext_batch.len(),
        1,
        "external must not see internal outbox rows"
    );
    assert_eq!(ext_batch[0].correlation_id, ext_id);

    // Internal reserves its own wakeup; external must not be able to confirm or prune it.
    let int_relay = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(int_batch) = internal
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: int_relay,
            limit: 10,
            lease_ttl_secs: 30,
            now_unix_ms: 3_500,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(int_batch.len(), 1);
    assert_eq!(int_batch[0].correlation_id, int_id);

    let KernelStoreResponse::OutboxConfirmed {
        confirmed_count: ext_confirm_int,
    } = external
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session: int_relay,
            outbox_seqs: vec![int_batch[0].outbox_seq],
            now_unix_ms: 3_600,
        })
        .unwrap()
    else {
        panic!("expected OutboxConfirmed");
    };
    assert_eq!(
        ext_confirm_int, 0,
        "external must not confirm internal outbox rows"
    );

    let KernelStoreResponse::OutboxConfirmed {
        confirmed_count: int_confirmed,
    } = internal
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session: int_relay,
            outbox_seqs: vec![int_batch[0].outbox_seq],
            now_unix_ms: 3_700,
        })
        .unwrap()
    else {
        panic!("expected OutboxConfirmed");
    };
    assert_eq!(int_confirmed, 1);

    let KernelStoreResponse::OutboxPruned {
        pruned_count: ext_pruned_int,
    } = external
        .execute(KernelStoreRequest::PruneOutbox { limit: 10 })
        .unwrap()
    else {
        panic!("expected OutboxPruned");
    };
    assert_eq!(
        ext_pruned_int, 0,
        "external must not prune internal confirmed outbox rows"
    );

    // External confirms and prunes its own wakeup; internal prunes its own wakeup.
    let KernelStoreResponse::OutboxConfirmed {
        confirmed_count: ext_confirmed,
    } = external
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session: ext_relay,
            outbox_seqs: vec![ext_batch[0].outbox_seq],
            now_unix_ms: 3_800,
        })
        .unwrap()
    else {
        panic!("expected OutboxConfirmed");
    };
    assert_eq!(ext_confirmed, 1);

    let KernelStoreResponse::OutboxPruned {
        pruned_count: ext_pruned,
    } = external
        .execute(KernelStoreRequest::PruneOutbox { limit: 10 })
        .unwrap()
    else {
        panic!("expected OutboxPruned");
    };
    assert_eq!(ext_pruned, 1);

    let KernelStoreResponse::OutboxPruned {
        pruned_count: int_pruned,
    } = internal
        .execute(KernelStoreRequest::PruneOutbox { limit: 10 })
        .unwrap()
    else {
        panic!("expected OutboxPruned");
    };
    assert_eq!(int_pruned, 1);
}

#[test]
fn memory_kernel_store_replays_lost_claim_retry_before_lease_expiry_without_double_claiming() {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let t0 = 1_796_850_000_000i64;

    // Scenario A: single queued orchestration — lost-claim retry before lease expiry must replay.
    let corr_1 = Uuid::new_v4();
    store
        .execute(KernelStoreRequest::Start {
            command: sample_start(corr_1, VisibilityBoundary::Internal, Some("q:solo")),
            artifact: None,
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    let solo_spec = ClaimSpec {
        queue: "q:solo".into(),
        holder: "worker-1".into(),
        lease_token: Uuid::new_v4(),
        sub_event_id: Uuid::new_v4(),
        node_name: "claim_solo".into(),
        idempotency_key: "claim-solo-1".into(),
        lease_ttl_secs: 60,
        now_unix_ms: t0 + 1_000,
    };
    let KernelStoreResponse::Claimed(Some(first_solo)) = store
        .execute(KernelStoreRequest::ClaimNext(solo_spec.clone()))
        .unwrap()
    else {
        panic!("expected initial Claimed(Some)");
    };
    assert!(!first_solo.replayed);
    assert_eq!(first_solo.head.correlation_id, corr_1);

    let mut solo_retry = solo_spec.clone();
    solo_retry.now_unix_ms = t0 + 5_000;
    let KernelStoreResponse::Claimed(Some(replayed_solo)) = store
        .execute(KernelStoreRequest::ClaimNext(solo_retry))
        .unwrap()
    else {
        panic!("lost-claim retry before lease expiry must replay committed claim");
    };
    assert!(replayed_solo.replayed);
    assert_eq!(replayed_solo.head.correlation_id, corr_1);
    assert_eq!(replayed_solo.event, first_solo.event);

    // Scenario B: two queued orchestrations — lost-claim retry must replay corr_a, NOT claim corr_b.
    let corr_a = Uuid::new_v4();
    let corr_b = Uuid::new_v4();
    let mut start_a = sample_start(corr_a, VisibilityBoundary::Internal, Some("q:pair"));
    start_a.idempotency_key = "start-a".into();
    let mut start_b = sample_start(corr_b, VisibilityBoundary::Internal, Some("q:pair"));
    start_b.idempotency_key = "start-b".into();
    store
        .execute(KernelStoreRequest::Start {
            command: start_a,
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 100,
        })
        .unwrap();
    store
        .execute(KernelStoreRequest::Start {
            command: start_b,
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 200,
        })
        .unwrap();

    let pair_spec = ClaimSpec {
        queue: "q:pair".into(),
        holder: "worker-1".into(),
        lease_token: Uuid::new_v4(),
        sub_event_id: Uuid::new_v4(),
        node_name: "claim_pair".into(),
        idempotency_key: "claim-pair-1".into(),
        lease_ttl_secs: 60,
        now_unix_ms: t0 + 2_000,
    };
    let KernelStoreResponse::Claimed(Some(first_pair)) = store
        .execute(KernelStoreRequest::ClaimNext(pair_spec.clone()))
        .unwrap()
    else {
        panic!("expected Claimed(Some) for corr_a");
    };
    assert_eq!(first_pair.head.correlation_id, corr_a);
    assert!(!first_pair.replayed);

    let mut pair_retry = pair_spec.clone();
    pair_retry.now_unix_ms = t0 + 6_000;
    let KernelStoreResponse::Claimed(Some(replayed_pair)) = store
        .execute(KernelStoreRequest::ClaimNext(pair_retry))
        .unwrap()
    else {
        panic!("expected replay of corr_a");
    };
    assert!(replayed_pair.replayed);
    assert_eq!(replayed_pair.head.correlation_id, corr_a);
    assert_eq!(replayed_pair.event, first_pair.event);

    // corr_b must remain untouched in Queued state.
    let KernelStoreResponse::Timeline { head: head_b, .. } = store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_b,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected Timeline for corr_b");
    };
    assert_eq!(head_b.status, OrchestrationStatus::Queued);
    assert_eq!(head_b.version, 1);

    // Reusing an already-committed sub_event_id with a different idempotency_key must Conflict.
    let colliding = ClaimSpec {
        queue: "q:pair".into(),
        holder: "worker-2".into(),
        lease_token: Uuid::new_v4(),
        sub_event_id: pair_spec.sub_event_id,
        node_name: "claim_collide".into(),
        idempotency_key: "claim-pair-other".into(),
        lease_ttl_secs: 60,
        now_unix_ms: t0 + 7_000,
    };
    assert!(matches!(
        store.execute(KernelStoreRequest::ClaimNext(colliding)),
        Err(KernelError::Conflict(_))
    ));

    // External boundary must not probe or replay an internal claim's sub_event_id when empty.
    let external = store.with_boundary(VisibilityBoundary::External);
    assert!(matches!(
        external.execute(KernelStoreRequest::ClaimNext(pair_spec)),
        Ok(KernelStoreResponse::Claimed(None))
    ));
}

#[test]
fn evaluator_and_store_reject_blank_usage_model_and_unroundtrippable_payloads() {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let t0 = 1_796_850_000_000i64;

    // Reject blank optional base_revision at Start (codec opt_str requires non-blank or null).
    let mut bad_start = sample_start(Uuid::new_v4(), VisibilityBoundary::Internal, Some("q:u"));
    bad_start.base_revision = Some("   ".into());
    assert!(matches!(
        store.execute(KernelStoreRequest::Start {
            command: bad_start,
            artifact: None,
            wakeup: None,
            now_unix_ms: t0,
        }),
        Err(KernelError::Validation(_))
    ));

    // Start and claim a valid orchestration.
    let corr_id = Uuid::new_v4();
    store
        .execute(KernelStoreRequest::Start {
            command: sample_start(corr_id, VisibilityBoundary::Internal, Some("q:u")),
            artifact: None,
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();
    let lease_token = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(claimed)) = store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "q:u".into(),
            holder: "worker-1".into(),
            lease_token,
            sub_event_id: Uuid::new_v4(),
            node_name: "claim".into(),
            idempotency_key: "claim-u".into(),
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 1_000,
        }))
        .unwrap()
    else {
        panic!("expected Claimed(Some)");
    };

    // Finding 4: CompleteSucceeded with blank or whitespace UsageMetrics.model must fail validation.
    for blank_model in ["", "   "] {
        let res = store.execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: claimed.head.version,
            expected_last_seq: claimed.head.last_seq,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "done_bad_usage".into(),
                actor_id: "worker-1".into(),
                idempotency_key: format!("finish-bad-ok-{}", blank_model.len()),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                action: TransitionAction::CompleteSucceeded {
                    lease_token: Some(lease_token),
                    final_stage: "implement".into(),
                    result_revision: None,
                    summary: "done".into(),
                    usage: Some(UsageMetrics {
                        input_tokens: 100,
                        output_tokens: 50,
                        latency_ms: 250,
                        model: blank_model.into(),
                    }),
                },
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 2_000,
        });
        assert!(
            matches!(res, Err(KernelError::Validation(_))),
            "CompleteSucceeded with blank usage.model `{blank_model:?}` must be rejected, got {res:?}"
        );
    }

    // Finding 4: CompleteFailed with blank or whitespace UsageMetrics.model must fail validation.
    for blank_model in ["", "\t "] {
        let res = store.execute(KernelStoreRequest::Transition {
            correlation_id: corr_id,
            expected_version: claimed.head.version,
            expected_last_seq: claimed.head.last_seq,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "fail_bad_usage".into(),
                actor_id: "worker-1".into(),
                idempotency_key: format!("finish-bad-fail-{}", blank_model.len()),
                causation_ids: Vec::new(),
                artifact_sha256: None,
                action: TransitionAction::CompleteFailed {
                    lease_token: Some(lease_token),
                    final_stage: "implement".into(),
                    error_code: "gate_failed".into(),
                    detail: "test failed".into(),
                    usage: Some(UsageMetrics {
                        input_tokens: 100,
                        output_tokens: 50,
                        latency_ms: 250,
                        model: blank_model.into(),
                    }),
                },
            },
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 2_500,
        });
        assert!(
            matches!(res, Err(KernelError::Validation(_))),
            "CompleteFailed with blank usage.model `{blank_model:?}` must be rejected, got {res:?}"
        );
    }

    // Also reject blank optional strings whose codec (opt_str) forbids blank strings.
    let bad_rev = store.execute(KernelStoreRequest::Transition {
        correlation_id: corr_id,
        expected_version: claimed.head.version,
        expected_last_seq: claimed.head.last_seq,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "done_bad_rev".into(),
            actor_id: "worker-1".into(),
            idempotency_key: "finish-bad-rev".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::CompleteSucceeded {
                lease_token: Some(lease_token),
                final_stage: "implement".into(),
                result_revision: Some("".into()),
                summary: "done".into(),
                usage: None,
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 2_600,
    });
    assert!(matches!(bad_rev, Err(KernelError::Validation(_))));

    let bad_reason = store.execute(KernelStoreRequest::Transition {
        correlation_id: corr_id,
        expected_version: claimed.head.version,
        expected_last_seq: claimed.head.last_seq,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "enqueue_bad_reason".into(),
            actor_id: "worker-1".into(),
            idempotency_key: "enqueue-bad-reason".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::EnqueueStage {
                stage: "review".into(),
                queue: "q:review".into(),
                reason: Some("  ".into()),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 2_700,
    });
    assert!(matches!(bad_reason, Err(KernelError::Validation(_))));

    // Orchestration remained clean (unpoisoned) in Leased state and every stored event decodes.
    let KernelStoreResponse::Timeline { head, events } = store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: corr_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected Timeline");
    };
    assert_eq!(head.status, OrchestrationStatus::Leased);
    assert_eq!(head.version, 2);
    assert_eq!(events.len(), 2);
    for ev in &events {
        let decoded =
            SubEventPayload::from_json_value(&ev.node_kind, &ev.payload.to_json_value()).unwrap();
        assert_eq!(decoded, ev.payload);
    }
}

#[test]
fn evaluate_transition_rejects_blank_usage_model_in_succeeded_and_failed_branches() {
    let t0 = 1_796_850_000_000i64;
    let corr_id = Uuid::new_v4();
    let (head, _) = evaluate_start(
        &sample_start(corr_id, VisibilityBoundary::Internal, Some("q:u")),
        t0,
    )
    .unwrap();
    let lease_token = Uuid::new_v4();
    let (leased_head, _) = evaluate_transition(
        &head,
        &TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "claim".into(),
            actor_id: "worker-1".into(),
            idempotency_key: "claim-direct".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::AcquireLease {
                stage: "implement".into(),
                queue: "q:u".into(),
                holder: "worker-1".into(),
                lease_token,
                lease_ttl_secs: 60,
            },
        },
        t0 + 1_000,
    )
    .unwrap();

    let ok_blank = evaluate_transition(
        &leased_head,
        &TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "complete_ok".into(),
            actor_id: "worker-1".into(),
            idempotency_key: "ok-blank".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::CompleteSucceeded {
                lease_token: Some(lease_token),
                final_stage: "implement".into(),
                result_revision: None,
                summary: "done".into(),
                usage: Some(UsageMetrics {
                    input_tokens: 10,
                    output_tokens: 5,
                    latency_ms: 50,
                    model: "".into(),
                }),
            },
        },
        t0 + 2_000,
    );
    assert!(matches!(ok_blank, Err(KernelError::Validation(_))));

    let fail_blank = evaluate_transition(
        &leased_head,
        &TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "complete_fail".into(),
            actor_id: "worker-1".into(),
            idempotency_key: "fail-blank".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::CompleteFailed {
                lease_token: Some(lease_token),
                final_stage: "implement".into(),
                error_code: "gate_failed".into(),
                detail: "failed".into(),
                usage: Some(UsageMetrics {
                    input_tokens: 10,
                    output_tokens: 5,
                    latency_ms: 50,
                    model: "   ".into(),
                }),
            },
        },
        t0 + 2_000,
    );
    assert!(matches!(fail_blank, Err(KernelError::Validation(_))));
}
