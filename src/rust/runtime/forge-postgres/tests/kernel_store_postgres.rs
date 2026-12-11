//! End-to-end PostgreSQL 16 contract tests for `PgKernelStore` (`forge_kernel` schema,
//! CAS transitions, `SKIP LOCKED` claiming, RLS boundary isolation, and append-only ACLs).

#![cfg(feature = "test-support")]

use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{PgConfig, PgKernelStore};
use forge_work::kernel::{
    task_dispatch_wakeup, ArtifactBlob, ClaimSpec, KernelError, KernelStoreRequest,
    KernelStoreResponse, LifecycleKind, NodeRole, OrchestrationStatus, StartOrchestrationCommand,
    TransitionAction, TransitionCommand, UsageMetrics, VisibilityBoundary,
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
    let start_wakeup = task_dispatch_wakeup(start_cmd.sub_event_id, internal_id, "codex").unwrap();
    let KernelStoreResponse::Committed(started) = internal_store
        .execute(KernelStoreRequest::Start {
            command: start_cmd.clone(),
            artifact: None,
            wakeup: Some(start_wakeup),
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
        client
            .execute("DELETE FROM forge_kernel.sub_events", &[])
            .await
    });
    assert!(
        denied.is_err(),
        "sub_events must reject DELETE by worker roles"
    );
}

#[test]
fn pg_kernel_store_enforces_outbox_boundary_rls_lost_claim_replay_and_usage_check() {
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
    let internal_relay = PgKernelStore::new(relay_cfg.clone(), VisibilityBoundary::Internal);
    let external_relay = PgKernelStore::new(relay_cfg, VisibilityBoundary::External);

    let t0 = 1_796_850_100_000i64;
    let int_id = Uuid::new_v4();
    let ext_id = Uuid::new_v4();

    // Finding 1 & Slice 2 Finding 2: External relay/reader must not observe internal outbox wakeups
    // OR load internal artifacts by known digest (migration 0084 outbox RLS + migration 0085 artifact RLS).
    let int_art =
        ArtifactBlob::from_bytes("text/plain", b"internal secret prompt".to_vec()).unwrap();
    let ext_art = ArtifactBlob::from_bytes("text/plain", b"external prompt".to_vec()).unwrap();
    let mut int_cmd = make_start(
        int_id,
        VisibilityBoundary::Internal,
        Some("q:defects"),
        "start-def-int",
    );
    int_cmd.artifact_sha256 = Some(int_art.sha256.clone());
    let int_wakeup = task_dispatch_wakeup(int_cmd.sub_event_id, int_id, "codex").unwrap();
    internal_store
        .execute(KernelStoreRequest::Start {
            command: int_cmd,
            artifact: Some(int_art.clone()),
            wakeup: Some(int_wakeup),
            now_unix_ms: t0,
        })
        .unwrap();
    let mut ext_cmd = make_start(
        ext_id,
        VisibilityBoundary::External,
        Some("q:defects"),
        "start-def-ext",
    );
    ext_cmd.artifact_sha256 = Some(ext_art.sha256.clone());
    let ext_wakeup = task_dispatch_wakeup(ext_cmd.sub_event_id, ext_id, "muse").unwrap();
    external_store
        .execute(KernelStoreRequest::Start {
            command: ext_cmd,
            artifact: Some(ext_art.clone()),
            wakeup: Some(ext_wakeup),
            now_unix_ms: t0 + 1_000,
        })
        .unwrap();

    // Artifact RLS & SQL boundary check: external_store must NOT load int_art even knowing its sha256.
    let ext_load_int = external_store
        .execute(KernelStoreRequest::LoadArtifact {
            sha256: int_art.sha256.clone(),
        })
        .unwrap();
    assert!(matches!(
        ext_load_int,
        KernelStoreResponse::ArtifactLoaded(None)
    ));
    let ext_load_ext = external_store
        .execute(KernelStoreRequest::LoadArtifact {
            sha256: ext_art.sha256.clone(),
        })
        .unwrap();
    assert!(matches!(
        ext_load_ext,
        KernelStoreResponse::ArtifactLoaded(Some(_))
    ));

    let ext_session = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(ext_rows) = external_relay
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: ext_session,
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: t0 + 2_000,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(ext_rows.len(), 1);
    assert_eq!(ext_rows[0].correlation_id, ext_id);

    let int_session = Uuid::new_v4();
    let KernelStoreResponse::OutboxReserved(int_rows) = internal_relay
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: int_session,
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: t0 + 2_100,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(int_rows.len(), 1);
    assert_eq!(int_rows[0].correlation_id, int_id);

    let KernelStoreResponse::OutboxConfirmed { confirmed_count } = external_relay
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session: int_session,
            outbox_seqs: vec![int_rows[0].outbox_seq],
            now_unix_ms: t0 + 2_200,
        })
        .unwrap()
    else {
        panic!("expected OutboxConfirmed");
    };
    assert_eq!(confirmed_count, 0);

    internal_relay
        .execute(KernelStoreRequest::ConfirmOutbox {
            relay_session: int_session,
            outbox_seqs: vec![int_rows[0].outbox_seq],
            now_unix_ms: t0 + 2_300,
        })
        .unwrap();
    let KernelStoreResponse::OutboxPruned { pruned_count } = external_relay
        .execute(KernelStoreRequest::PruneOutbox { limit: 16 })
        .unwrap()
    else {
        panic!("expected OutboxPruned");
    };
    assert_eq!(pruned_count, 0);

    // Finding 2: Lost-claim retry before lease expiry replays int_id instead of failing or claiming ext_id.
    let claim_spec = ClaimSpec {
        queue: "q:defects".into(),
        holder: "worker-pg-1".into(),
        lease_token: Uuid::new_v4(),
        sub_event_id: Uuid::new_v4(),
        node_name: "pg_claim_1".into(),
        idempotency_key: "pg-claim-1".into(),
        lease_ttl_secs: 60,
        now_unix_ms: t0 + 3_000,
    };
    let KernelStoreResponse::Claimed(Some(first_claim)) = internal_store
        .execute(KernelStoreRequest::ClaimNext(claim_spec.clone()))
        .unwrap()
    else {
        panic!("expected Claimed(Some)");
    };
    assert!(!first_claim.replayed);
    assert_eq!(first_claim.head.correlation_id, int_id);

    let mut retry_spec = claim_spec.clone();
    retry_spec.now_unix_ms = t0 + 5_000;
    let KernelStoreResponse::Claimed(Some(replayed_claim)) = internal_store
        .execute(KernelStoreRequest::ClaimNext(retry_spec))
        .unwrap()
    else {
        panic!("expected replayed Claimed(Some)");
    };
    assert!(replayed_claim.replayed);
    assert_eq!(replayed_claim.head.correlation_id, int_id);
    assert_eq!(replayed_claim.event, first_claim.event);

    // Finding 4: Blank UsageMetrics.model is rejected before committing to PG.
    let blank_err = internal_store.execute(KernelStoreRequest::Transition {
        correlation_id: int_id,
        expected_version: first_claim.head.version,
        expected_last_seq: first_claim.head.last_seq,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "blank_usage".into(),
            actor_id: "worker-pg-1".into(),
            idempotency_key: "blank-usage-1".into(),
            causation_ids: Vec::new(),
            artifact_sha256: None,
            action: TransitionAction::CompleteSucceeded {
                lease_token: Some(claim_spec.lease_token),
                final_stage: "implement".into(),
                result_revision: None,
                summary: "should fail".into(),
                usage: Some(UsageMetrics {
                    input_tokens: 1,
                    output_tokens: 1,
                    latency_ms: 1,
                    model: "".into(),
                }),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 6_000,
    });
    assert!(matches!(blank_err, Err(KernelError::Validation(_))));
}

#[test]
fn pg_kernel_store_rejects_unentitled_artifact_reference_across_boundaries_on_pg16() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let worker_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("mission-control")
    };
    let other_owner_cfg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("other-owner")
    };
    let internal_store = PgKernelStore::new(worker_cfg.clone(), VisibilityBoundary::Internal);
    let external_store = PgKernelStore::new(worker_cfg, VisibilityBoundary::External);
    let other_owner_store = PgKernelStore::new(other_owner_cfg, VisibilityBoundary::Internal);

    let t0 = 1_796_860_100_000i64;
    let int_art =
        ArtifactBlob::from_bytes("text/plain", b"pg16 internal secret artifact".to_vec()).unwrap();
    let int_id = Uuid::new_v4();
    let mut int_cmd = make_start(
        int_id,
        VisibilityBoundary::Internal,
        Some("q:f1"),
        "pg16-f1-int-start",
    );
    int_cmd.artifact_sha256 = Some(int_art.sha256.clone());
    internal_store
        .execute(KernelStoreRequest::Start {
            command: int_cmd,
            artifact: Some(int_art.clone()),
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    // External cannot attach int_art via Start without supplying matching bytes.
    let mut attack_start = make_start(
        Uuid::new_v4(),
        VisibilityBoundary::External,
        Some("q:f1"),
        "pg16-f1-attack-start",
    );
    attack_start.artifact_sha256 = Some(int_art.sha256.clone());
    let start_err = external_store.execute(KernelStoreRequest::Start {
        command: attack_start,
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 1_000,
    });
    assert!(matches!(start_err, Err(KernelError::Unauthorized(_))));

    // External starts a clean orchestration, then tries to attach int_art via Transition.
    let ext_id = Uuid::new_v4();
    external_store
        .execute(KernelStoreRequest::Start {
            command: make_start(
                ext_id,
                VisibilityBoundary::External,
                Some("q:f1"),
                "pg16-f1-ext-start",
            ),
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 2_000,
        })
        .unwrap();

    let tx_err = external_store.execute(KernelStoreRequest::Transition {
        correlation_id: ext_id,
        expected_version: 1,
        expected_last_seq: 1,
        command: TransitionCommand {
            sub_event_id: Uuid::new_v4(),
            node_name: "pg16.attack_tx".into(),
            actor_id: "external-worker".into(),
            idempotency_key: "pg16-f1-attack-tx".into(),
            causation_ids: Vec::new(),
            artifact_sha256: Some(int_art.sha256.clone()),
            action: TransitionAction::BlockStage {
                lease_token: None,
                blocker_code: "awaiting_review".into(),
                detail: "attempt to attach internal artifact on PG16".into(),
            },
        },
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 3_000,
    });
    assert!(matches!(tx_err, Err(KernelError::Unauthorized(_))));

    // External still cannot load int_art under migration 0085 RLS.
    assert_eq!(
        external_store
            .execute(KernelStoreRequest::LoadArtifact {
                sha256: int_art.sha256.clone(),
            })
            .unwrap(),
        KernelStoreResponse::ArtifactLoaded(None)
    );

    // Cross-owner cannot attach int_art either.
    let mut other_cmd = make_start(
        Uuid::new_v4(),
        VisibilityBoundary::Internal,
        Some("q:f1"),
        "pg16-f1-other-owner",
    );
    other_cmd.owner_id = "other-owner".into();
    other_cmd.artifact_sha256 = Some(int_art.sha256.clone());
    let other_err = other_owner_store.execute(KernelStoreRequest::Start {
        command: other_cmd,
        artifact: None,
        wakeup: None,
        now_unix_ms: t0 + 4_000,
    });
    assert!(matches!(other_err, Err(KernelError::Unauthorized(_))));

    // Legitimate path: external supplies matching bytes on Transition, then reuses digest without bytes.
    let ext_art =
        ArtifactBlob::from_bytes("text/plain", b"pg16 external artifact".to_vec()).unwrap();
    external_store
        .execute(KernelStoreRequest::Transition {
            correlation_id: ext_id,
            expected_version: 1,
            expected_last_seq: 1,
            command: TransitionCommand {
                sub_event_id: Uuid::new_v4(),
                node_name: "pg16.ext_attach".into(),
                actor_id: "external-worker".into(),
                idempotency_key: "pg16-f1-ext-attach".into(),
                causation_ids: Vec::new(),
                artifact_sha256: Some(ext_art.sha256.clone()),
                action: TransitionAction::BlockStage {
                    lease_token: None,
                    blocker_code: "awaiting_review".into(),
                    detail: "legitimate external artifact".into(),
                },
            },
            artifact: Some(ext_art.clone()),
            wakeup: None,
            now_unix_ms: t0 + 5_000,
        })
        .unwrap();

    let mut reuse_cmd = make_start(
        Uuid::new_v4(),
        VisibilityBoundary::External,
        Some("q:f1"),
        "pg16-f1-ext-reuse",
    );
    reuse_cmd.artifact_sha256 = Some(ext_art.sha256.clone());
    let reused = external_store
        .execute(KernelStoreRequest::Start {
            command: reuse_cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: t0 + 6_000,
        })
        .unwrap();
    assert!(matches!(reused, KernelStoreResponse::Committed(_)));
}

/// Regression: a scoped `INSERT ... ON CONFLICT (sha256) DO NOTHING` of a new
/// artifact must be admitted. PostgreSQL applies `artifacts_boundary_select`
/// to that statement's new row, and migration 0085 only matches a later
/// sub_event, so the insert was SQLSTATE 42501 and dispatch returned 403
/// `denied`. The same-transaction proof recorded by the 0086 BEFORE INSERT
/// trigger is what makes the conflict check true; a second start of the same
/// bytes must still dedup, and another owner must not observe the body.
#[test]
fn pg_kernel_start_admits_on_conflict_artifact_insert_for_scoped_owner() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let host = cluster.root.display().to_string();
    let store = PgKernelStore::new(
        PgConfig {
            host: host.clone(),
            user: "forge_coding_worker".into(),
            ..PgConfig::new("mission-control")
        },
        VisibilityBoundary::Internal,
    );
    let artifact = ArtifactBlob::from_bytes(
        "application/json",
        br#"{"probe":"on-conflict-admission"}"#.to_vec(),
    )
    .unwrap();
    let t0 = 1_796_850_000_000i64;
    let first_id = Uuid::new_v4();
    let mut first = make_start(
        first_id,
        VisibilityBoundary::Internal,
        Some("codex:implement"),
        "on-conflict-admit-1",
    );
    first.artifact_sha256 = Some(artifact.sha256.clone());
    let started = store
        .execute(KernelStoreRequest::Start {
            command: first,
            artifact: Some(artifact.clone()),
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap_or_else(|err| panic!("scoped artifact start must be admitted, got {err:?}"));
    assert!(matches!(started, KernelStoreResponse::Committed(_)));

    let mut second = make_start(
        Uuid::new_v4(),
        VisibilityBoundary::Internal,
        Some("codex:implement"),
        "on-conflict-admit-dedup",
    );
    second.artifact_sha256 = Some(artifact.sha256.clone());
    let deduped = store
        .execute(KernelStoreRequest::Start {
            command: second,
            artifact: Some(artifact.clone()),
            wakeup: None,
            now_unix_ms: t0 + 1_000,
        })
        .unwrap_or_else(|err| panic!("content-addressed reinsert must be admitted, got {err:?}"));
    assert!(matches!(deduped, KernelStoreResponse::Committed(_)));

    let other = PgKernelStore::new(
        PgConfig {
            host,
            user: "forge_coding_worker".into(),
            ..PgConfig::new("other-owner")
        },
        VisibilityBoundary::Internal,
    );
    let hidden = other
        .execute(KernelStoreRequest::LoadArtifact {
            sha256: artifact.sha256.clone(),
        })
        .unwrap();
    assert_eq!(
        hidden,
        KernelStoreResponse::ArtifactLoaded(None),
        "same-transaction proof must not let another owner read the artifact"
    );
}
