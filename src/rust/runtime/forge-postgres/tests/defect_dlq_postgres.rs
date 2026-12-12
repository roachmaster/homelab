//! Disposable PostgreSQL 16 integration tests for Slice 6 Defect DLQ routes
//! (`defect.dlq.claim`, `defect.dlq.settle`), lease expiry, `unclaimed_pool`
//! escalation + `FORGE_DEFECTS` outbox emission, and Main-guardian
//! `QuarantinePrecheck` ledger updates against the real migration `0087`
//! `forge_kernel.branch_defects` schema under internal RLS.

#![cfg(feature = "test-support")]

use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{PgConfig, PgDefectDlqStore};
use forge_work::branch_guardian::dlq::{
    dispatch_dlq, dlq_bridge, DefectStatus, DlqClaimRequest, DlqContext, DlqDestination, DlqError,
    DlqRequest, DlqResponse, DlqSettleOutcome, DlqSettleRequest, CODING_WORKER_PRINCIPAL,
};
use forge_work::branch_guardian::VerificationOrder;
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc,
};
use uuid::Uuid;

async fn seed_rc_defect(
    client: &mut tokio_postgres::Client,
    owner: &str,
    project: &str,
    author: &str,
    culprit_oid: &str,
    max_attempts: i16,
) -> (Uuid, Uuid) {
    let turn_id = Uuid::new_v4();
    let defect_id = Uuid::new_v4();
    let body = format!("rc-smoke failure log for {culprit_oid}").into_bytes();
    let artifact_sha = format!("{:x}", Sha256::digest(&body));
    let byte_len = i32::try_from(body.len()).unwrap();
    let source_branch = format!("refs/heads/feature/{author}");
    let anchor = "a".repeat(40);
    let tree = "1".repeat(40);

    client
        .batch_execute(&format!(
            "SELECT pg_catalog.set_config('forge.kernel_owner', '{owner}', false), \
                    pg_catalog.set_config('forge.kernel_boundary', 'internal', false);"
        ))
        .await
        .unwrap();
    let tx = client.transaction().await.unwrap();
    tx
        .execute(
            "INSERT INTO forge_kernel.artifacts (sha256, media_type, byte_len, body) \
             VALUES ($1, 'text/plain', $2, $3) ON CONFLICT DO NOTHING",
            &[&artifact_sha, &byte_len, &body],
        )
        .await
        .unwrap();
    tx
        .execute(
            "INSERT INTO forge_kernel.orchestrations \
             (correlation_id, owner_id, project_alias, lifecycle_kind, visibility_boundary, \
              current_stage, status, overview) \
             VALUES ($1, $2, $3, 'branch_guardian', 'internal', 'quarantined', 'blocked', '{}'::jsonb)",
            &[&turn_id, &owner, &project],
        )
        .await
        .unwrap();
    let sub_id = Uuid::new_v4();
    let idem = format!("seed:{turn_id}");
    tx
        .execute(
            "INSERT INTO forge_kernel.sub_events \
             (correlation_id, seq, sub_event_id, node_role, node_kind, node_name, actor_id, \
              idempotency_key, causation_ids, artifact_sha256, payload) \
             VALUES ($1, 1, $2, 'starting', 'branch_guardian', 'quarantined', 'forge_branch_guardian', \
                     $3, '{}'::uuid[], $4, '{}'::jsonb)",
            &[&turn_id, &sub_id, &idem, &artifact_sha],
        )
        .await
        .unwrap();
    tx
        .execute(
            "INSERT INTO forge_kernel.branch_defects \
             (defect_id, owner_id, project_alias, guardian_turn_id, failed_tier, required_order, \
              healthy_anchor_oid, healthy_tree_sha, culprit_oid, author_agent, source_branch, \
              repro_target, failure_summary, failure_artifact_sha256, max_attempts) \
             VALUES ($1, $2, $3, $4, 'rc', 3, $5, $6, $7, $8, $9, 'rc-smoke', \
                     'order-3 browser e2e failed', $10, $11)",
            &[
                &defect_id,
                &owner,
                &project,
                &turn_id,
                &anchor,
                &tree,
                &culprit_oid,
                &author,
                &source_branch,
                &artifact_sha,
                &max_attempts,
            ],
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (turn_id, defect_id)
}

#[test]
fn defect_dlq_claim_lease_expiry_and_settle_against_real_0087_ledger() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let worker_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("mission-control")
    };
    let (turn_id, defect_id) = rt.block_on(async {
        let mut client = cluster.connect("forge_coding_worker").await.unwrap();
        seed_rc_defect(
            &mut client,
            "mission-control",
            "homelab",
            "agy",
            &"b".repeat(40),
            2,
        )
        .await
    });

    let clock_ms = Arc::new(AtomicI64::new(1_796_950_000_000));
    let clock_clone = Arc::clone(&clock_ms);
    let store = PgDefectDlqStore::with_clock(
        worker_pg,
        Arc::new(move || clock_clone.load(Ordering::SeqCst)),
    );
    let bridge = dlq_bridge().unwrap();
    let ctx = DlqContext {
        principal: CODING_WORKER_PRINCIPAL,
        store: &store,
    };

    // Another agent cannot claim agy's open defect before escalation.
    let DlqResponse::Claimed(grok_early) = dispatch_dlq(
        &bridge,
        DlqDestination::Claim,
        "corr-grok-early",
        DlqRequest::Claim(DlqClaimRequest {
            agent: "grok".into(),
            project_alias: Some("homelab".into()),
            defect_id: None,
            lease_ttl_secs: 60,
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected Claimed");
    };
    assert!(grok_early.is_none());

    // Author agent agy claims the defect via defect.dlq.claim.
    let DlqResponse::Claimed(Some(first_claim)) = dispatch_dlq(
        &bridge,
        DlqDestination::Claim,
        "corr-agy-1",
        DlqRequest::Claim(DlqClaimRequest {
            agent: "agy".into(),
            project_alias: Some("homelab".into()),
            defect_id: None,
            lease_ttl_secs: 60,
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected Claimed(Some)");
    };
    assert_eq!(first_claim.defect_id, defect_id);
    assert_eq!(first_claim.assigned_agent, "agy");
    assert_eq!(
        first_claim.required_order,
        VerificationOrder::RcExternalBrowserE2e
    );

    // Advance past lease expiry: stale lease_token settle is rejected, reclaim succeeds with a new token.
    clock_ms.fetch_add(65_000, Ordering::SeqCst);
    let expired_err = dispatch_dlq(
        &bridge,
        DlqDestination::Settle,
        "corr-agy-stale",
        DlqRequest::Settle(DlqSettleRequest {
            defect_id,
            lease_token: first_claim.lease_token,
            agent: "agy".into(),
            outcome: DlqSettleOutcome::RepairSubmitted {
                repair_commit_oid: "c".repeat(40),
                repair_tree_sha: "3".repeat(40),
                summary: None,
            },
        }),
        &ctx,
    )
    .unwrap_err();
    assert!(matches!(expired_err, DlqError::LeaseExpired(_)));

    let DlqResponse::Claimed(Some(reclaimed)) = dispatch_dlq(
        &bridge,
        DlqDestination::Claim,
        "corr-agy-reclaim",
        DlqRequest::Claim(DlqClaimRequest {
            agent: "agy".into(),
            project_alias: Some("homelab".into()),
            defect_id: None,
            lease_ttl_secs: 120,
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected reclaimed defect");
    };
    assert_eq!(reclaimed.defect_id, defect_id);
    assert_ne!(reclaimed.lease_token, first_claim.lease_token);

    // Settle with RepairSubmitted -> verifying_high_order, still visible to Main guardian precheck.
    let DlqResponse::Settled(repair_receipt) = dispatch_dlq(
        &bridge,
        DlqDestination::Settle,
        "corr-agy-repair",
        DlqRequest::Settle(DlqSettleRequest {
            defect_id,
            lease_token: reclaimed.lease_token,
            agent: "agy".into(),
            outcome: DlqSettleOutcome::RepairSubmitted {
                repair_commit_oid: "c".repeat(40),
                repair_tree_sha: "3".repeat(40),
                summary: Some("applied order-3 fix".into()),
            },
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected Settled");
    };
    assert_eq!(repair_receipt.status, DefectStatus::VerifyingHighOrder);
    let open = store
        .open_elevated_defect("homelab", "refs/heads/feature/agy")
        .unwrap()
        .expect("verifying_high_order defect must remain open for precheck");
    assert_eq!(open.defect_id, defect_id);
    assert_eq!(open.required_order, VerificationOrder::RcExternalBrowserE2e);

    // Precheck failure #1 increments repair_attempts (1 < max_attempts 2) -> re-opens.
    let after_fail1 = store
        .record_precheck_failure(defect_id, Some(&"4".repeat(40)))
        .unwrap();
    assert_eq!(after_fail1, DefectStatus::Open);

    // Author re-claims and exhausts budget -> unclaimed_pool + atomic FORGE_DEFECTS outbox row.
    let DlqResponse::Claimed(Some(attempt2)) = dispatch_dlq(
        &bridge,
        DlqDestination::Claim,
        "corr-agy-2",
        DlqRequest::Claim(DlqClaimRequest {
            agent: "agy".into(),
            project_alias: Some("homelab".into()),
            defect_id: None,
            lease_ttl_secs: 120,
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected attempt 2 claim");
    };
    let DlqResponse::Settled(escalated) = dispatch_dlq(
        &bridge,
        DlqDestination::Settle,
        "corr-agy-escalate",
        DlqRequest::Settle(DlqSettleRequest {
            defect_id,
            lease_token: attempt2.lease_token,
            agent: "agy".into(),
            outcome: DlqSettleOutcome::EscalateBudgetSpent {
                attempt_tree_sha: Some("5".repeat(40)),
                summary: "repair budget exhausted".into(),
            },
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected escalated receipt");
    };
    assert_eq!(escalated.status, DefectStatus::UnclaimedPool);
    assert_eq!(
        escalated.notification.as_ref().map(|n| n.subject.as_str()),
        Some("forge.defects.rc.unclaimed")
    );

    // Confirm atomic FORGE_DEFECTS outbox row persisted in PG16.
    let (stream_name, subject): (String, String) = rt.block_on(async {
        let client = cluster.connect("forge_event_relay").await.unwrap();
        client
            .batch_execute(
                "SELECT pg_catalog.set_config('forge.kernel_owner', 'mission-control', false), \
                        pg_catalog.set_config('forge.kernel_boundary', 'internal', false);",
            )
            .await
            .unwrap();
        let row = client
            .query_one(
                "SELECT stream_name, subject FROM forge_kernel.outbox \
                  WHERE correlation_id = $1 ORDER BY outbox_seq DESC LIMIT 1",
                &[&turn_id],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    });
    assert_eq!(stream_name, "FORGE_DEFECTS");
    assert_eq!(subject, "forge.defects.rc.unclaimed");

    // Grok now claims from unclaimed_pool, submits repair, and Main resolves it on promotion.
    let DlqResponse::Claimed(Some(pool_claim)) = dispatch_dlq(
        &bridge,
        DlqDestination::Claim,
        "corr-grok-pool",
        DlqRequest::Claim(DlqClaimRequest {
            agent: "grok".into(),
            project_alias: Some("homelab".into()),
            defect_id: None,
            lease_ttl_secs: 120,
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected pool claim by grok");
    };
    assert_eq!(pool_claim.assigned_agent, "grok");
    assert_eq!(pool_claim.repair_branch(), "refs/heads/feature/grok");

    let DlqResponse::Settled(grok_repair) = dispatch_dlq(
        &bridge,
        DlqDestination::Settle,
        "corr-grok-repair",
        DlqRequest::Settle(DlqSettleRequest {
            defect_id,
            lease_token: pool_claim.lease_token,
            agent: "grok".into(),
            outcome: DlqSettleOutcome::RepairSubmitted {
                repair_commit_oid: "d".repeat(40),
                repair_tree_sha: "6".repeat(40),
                summary: Some("grok fixed rc-smoke".into()),
            },
        }),
        &ctx,
    )
    .unwrap() else {
        panic!("expected grok repair settlement");
    };
    assert_eq!(grok_repair.status, DefectStatus::VerifyingHighOrder);
    // Peer agent's repair branch is also gated by QuarantinePrecheck until resolved.
    let peer_open = store
        .open_elevated_defect("homelab", "refs/heads/feature/grok")
        .unwrap()
        .expect("reassigned verifying_high_order defect must gate peer repair branch");
    assert_eq!(peer_open.defect_id, defect_id);

    store.resolve_defect(defect_id, &"e".repeat(40)).unwrap();
    assert!(store
        .open_elevated_defect("homelab", "refs/heads/feature/agy")
        .unwrap()
        .is_none());
    assert!(store
        .open_elevated_defect("homelab", "refs/heads/feature/grok")
        .unwrap()
        .is_none());
}
