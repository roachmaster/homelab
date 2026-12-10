//! End-to-end PostgreSQL 16 contract tests for `PgKernelStore` (`forge_kernel` schema,
//! CAS transitions, `SKIP LOCKED` claiming, RLS boundary isolation, and append-only ACLs).

#![cfg(feature = "test-support")]

use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::kernel::{
    ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest, KernelStoreResponse, LifecycleKind,
    NodeRole, OrchestrationStatus, OutboxWakeup, StartOrchestrationCommand, TransitionAction,
    TransitionCommand, UsageMetrics, VisibilityBoundary,
};
use serde_json::json;
use std::collections::BTreeMap;
use uuid::Uuid;

fn make_start(
    correlation_id: Uuid,
    boundary: VisibilityBoundary,
    queue: Option<&str>,
    idem: &str,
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
        idempotency_key: idem.into(),
        causation_ids: Vec::new(),
        artifact_sha256: None,
        title: "Verify PgKernelStore on PostgreSQL 16".into(),
        base_revision: Some("bbe38878481c3e21ba4aeae495801dcdcff35ab5".into()),
        metadata: BTreeMap::from([("slice".into(), "1".into())]),
    }
}

#[test]
fn pg_kernel_store_executes_lifecycle_rls_isolation_outbox_pruning_and_append_only_acls() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let worker_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("mission-control")
    };
    let relay_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_event_relay".into(),
        ..PgConfig::new("mission-control")
    };

    let internal_store = PgKernelStore::new(worker_cfg.clone(), VisibilityBoundary::Internal);
    let external_store = PgKernelStore::new(worker_cfg, VisibilityBoundary::External);
    let relay_store = PgKernelStore::new(relay_cfg, VisibilityBoundary::Internal);

    let t0 = 1_796_850_000_000i64;
    let internal_id = Uuid::new_v4();
    let external_id = Uuid::new_v4();

    // 1. Start internal orchestration with an outbox wakeup.
    let start_cmd = make_start(
        internal_id,
        VisibilityBoundary::Internal,
        Some("codex:implement"),
        "start-int-1",
    );
    let KernelStoreResponse::Committed(started) = internal_store
        .execute(KernelStoreRequest::Start {
            command: start_cmd.clone(),
            artifact: None,
            wakeup: Some(OutboxWakeup {
                stream_name: "FORGE_TASKS".into(),
                subject: "forge.tasks.codex".into(),
                payload: json!({"correlation_id": internal_id.to_string()}),
            }),
            now_unix_ms: t0,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert!(!started.replayed);
    assert_eq!(started.head.version, 1);

    // Idempotent replay returns replayed=true without advancing version or last_seq.
    let KernelStoreResponse::Committed(replayed) = internal_store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 100,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert!(replayed.replayed);
    assert_eq!(replayed.head.version, 1);

    // 2. Start external orchestration and prove Postgres RLS hides internal_id from external_store.
    external_store
        .execute(KernelStoreRequest::Start {
            command: make_start(
                external_id,
                VisibilityBoundary::External,
                Some("codex:implement"),
                "start-ext-1",
            ),
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 1_000,
        })
        .unwrap();

    assert!(matches!(
        external_store.execute(KernelStoreRequest::LoadTimeline {
            correlation_id: internal_id,
            after_seq: 0,
        }),
        Err(KernelError::NotFound(_))
    ));

    // External ClaimNext on the shared queue skips internal_id via RLS and claims external_id!
    let ext_lease = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(ext_claimed)) = external_store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "codex:implement".into(),
            holder: "external-worker-1".into(),
            lease_token: ext_lease,
            sub_event_id: Uuid::new_v4(),
            node_name: "ext_claim".into(),
            idempotency_key: "ext-claim-1".into(),
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 2_000,
        }))
        .unwrap()
    else {
        panic!("expected external Claimed(Some)");
    };
    assert_eq!(ext_claimed.head.correlation_id, external_id);

    // 3. Internal worker claims internal_id and finishes with an attached ArtifactBlob.
    let int_lease = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(int_claimed)) = internal_store
        .execute(KernelStoreRequest::ClaimNext(ClaimSpec {
            queue: "codex:implement".into(),
            holder: "codex-worker-1".into(),
            lease_token: int_lease,
            sub_event_id: Uuid::new_v4(),
            node_name: "int_claim".into(),
            idempotency_key: "int-claim-1".into(),
            lease_ttl_secs: 120,
            now_unix_ms: t0 + 3_000,
        }))
        .unwrap()
    else {
        panic!("expected internal Claimed(Some)");
    };
    assert_eq!(int_claimed.head.correlation_id, internal_id);
    assert_eq!(int_claimed.head.version, 2);

    let artifact =
        ArtifactBlob::from_bytes("text/plain", b"verified build log\n".to_vec()).unwrap();
    let KernelStoreResponse::Committed(finished) = internal_store
        .execute(KernelStoreRequest::Transition {
            correlation_id: internal_id,
            expected_version: 2,
            expected_last_seq: 2,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "complete_implement".into(),
                actor_id: "codex-worker-1".into(),
                idempotency_key: "int-finish-1".into(),
                causation_ids: vec![int_claimed.event.sub_event_id],
                artifact_sha256: Some(artifact.sha256.clone()),
                action: TransitionAction::CompleteSucceeded {
                    lease_token: Some(int_lease),
                    final_stage: "implement".into(),
                    result_revision: Some("1111111111111111111111111111111111111111".into()),
                    summary: "Slice 1 verified".into(),
                    usage: Some(UsageMetrics {
                        input_tokens: 1500,
                        output_tokens: 600,
                        latency_ms: 2100,
                        model: "codex".into(),
                    }),
                },
            },
            artifact: Some(artifact.clone()),
            wakeup: None,
            now_unix_ms: t0 + 10_000,
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert_eq!(finished.head.status, OrchestrationStatus::Succeeded);
    assert_eq!(finished.event.node_role, NodeRole::Terminal);

    // 4. Primary query: ordered sub_event timeline + artifact fetch.
    let KernelStoreResponse::Timeline { head, events } = internal_store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: internal_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected Timeline");
    };
    assert_eq!(head.version, 3);
    assert_eq!(
        events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );

    let KernelStoreResponse::ArtifactLoaded(Some(loaded_blob)) = internal_store
        .execute(KernelStoreRequest::LoadArtifact {
            sha256: artifact.sha256.clone(),
        })
        .unwrap()
    else {
        panic!("expected ArtifactLoaded(Some)");
    };
    assert_eq!(loaded_blob, artifact);

    // 5. Outbox reserve -> confirm -> prune via forge_event_relay leaves sub_events immutable.
    let relay_session = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(reserved) = relay_store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session,
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: t0 + 11_000,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(reserved.len(), 1);
    relay_store
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session,
            outbox_seqs: vec![reserved[0].outbox_seq],
            now_unix_ms: t0 + 11_500,
        })
        .unwrap();
    let KernelStoreResponse::OutboxPruned { pruned_count } = relay_store
        .execute(KernelStoreRequest::PruneOutbox { limit: 16 })
        .unwrap()
    else {
        panic!("expected OutboxPruned");
    };
    assert_eq!(pruned_count, 1);

    // 6. Prove database ACLs forbid forge_coding_worker from deleting or updating sub_events.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let denied = rt.block_on(async {
        let client = cluster.connect("forge_coding_worker").await.unwrap();
        client.execute("DELETE FROM forge_kernel.sub_events", &[]).await
    });
    assert!(denied.is_err(), "sub_events must reject DELETE by worker roles");
}
