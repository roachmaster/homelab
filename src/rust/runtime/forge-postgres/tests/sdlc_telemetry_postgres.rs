//! Disposable PostgreSQL 16 integration tests for the `0090` DORA-5 and TOC
//! telemetry views (`dora_metrics_v`, `toc_wip_aging_v`,
//! `toc_authorization_gate_summary_v`, `toc_authorization_gate_dwell_v`,
//! `defect_escape_distribution_v`).
//!
//! Seeding discipline (prereq-2 / Stage-2 ratchet): EVERY row is seeded
//! exclusively through production registrars (`register_work_queue_store` +
//! `register_service` via `Registry::new()...freeze()`, `PgDefectDlqStore`,
//! and idempotent management enrollment `enroll_kernel_principals`). Zero raw
//! SQL INSERT/UPDATE seed shortcuts are permitted.

#![cfg(feature = "test-support")]

use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use forge_postgres::boot::register_work_queue_store;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::{PgConfig, PgDefectDlqStore};
use forge_work::branch_guardian::dlq::{DefectCode, DefectRca, DefectStage};
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{
    empty_metadata, register_service_with_clock, AdvanceStageInput, BacklogEnqueueInput, BlockKind,
    OpenBlockDecisionInput, RecordStageFactInput, StageFact, TerminalOutcome, WorkItemKind,
    WorkQueueConfig, WorkState,
};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use uuid::Uuid;

fn build_service(
    pg: PgConfig,
    boundary: VisibilityBoundary,
    clock_ms: Arc<AtomicI64>,
) -> forge_work::work_queue::WorkQueueService<forge_postgres::PgWorkQueueStore> {
    let work_cfg = WorkQueueConfig::new(pg.owner.clone(), BTreeSet::from(["homelab".to_owned()]));
    let clock_clone = Arc::clone(&clock_ms);
    let frozen = Registry::new()
        .register(register_work_queue_store(pg, boundary).unwrap())
        .unwrap()
        .register(
            register_service_with_clock(
                work_cfg,
                Some(Arc::new(move || clock_clone.load(Ordering::SeqCst))),
            )
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .expect("production WorkQueue registrars must freeze cleanly");
    let (((), pg_factory), svc_factory) = frozen.into_factories();
    let store = pg_factory.create().unwrap();
    svc_factory.build(store).unwrap()
}

#[test]
fn telemetry_0090_views_compute_dora5_toc_gate_dwell_and_rls_via_production_registrars() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();

    let base_ms = chrono::Utc::now().timestamp_millis() - 600_000;
    let clock = Arc::new(AtomicI64::new(base_ms));
    let pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("mission-control")
    };
    let service = build_service(pg.clone(), VisibilityBoundary::Internal, Arc::clone(&clock));
    let dlq = PgDefectDlqStore::new(pg.clone());

    // 1. Feature item #1: full progression through production WorkQueueService registrars.
    //    Hits a resolved authorization_gate (30s wait dwell) while staying in `stage3_rc`,
    //    deploys at base+120s (60s after merged), then suffers a Stage-4 QA failure + DefectRca.
    let item1 = service
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("Q24-T1".into()),
            work_kind: WorkItemKind::Feature,
            title: "Telemetry Feature 1".into(),
            base_rank: 10,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/telemetry/a.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q24-pg16-item1".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms,
        })
        .unwrap()
        .item;

    clock.store(base_ms + 10_000, Ordering::SeqCst);
    let claimed1 = service
        .claim_next("homelab", "forge_coding_worker", Uuid::new_v4(), Some(600))
        .unwrap()
        .expect("enrolled worker must claim item1")
        .item;
    assert_eq!(claimed1.work_item_id, item1.work_item_id);
    assert_eq!(claimed1.work_state, WorkState::InProgress);

    let tree1 = "1".repeat(40);
    clock.store(base_ms + 30_000, Ordering::SeqCst);
    let s1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: claimed1.work_item_id,
            expected_version: claimed1.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree1.clone()),
            candidate_commit_oid: Some("a".repeat(40)),
            now_unix_ms: base_ms + 30_000,
        })
        .unwrap();

    clock.store(base_ms + 60_000, Ordering::SeqCst);
    service
        .record_stage_fact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree1.clone(),
            candidate_commit_oid: Some("a".repeat(40)),
            work_item_id: Some(s1.work_item_id),
            stage_fact: StageFact::Merged,
            actor_id: "forge-ci".into(),
            evidence_ref: "ev://q24/merged-1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 60_000,
        })
        .unwrap();
    let s2 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s1.work_item_id,
            expected_version: s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 60_000,
        })
        .unwrap();
    service
        .record_stage_fact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree1.clone(),
            candidate_commit_oid: None,
            work_item_id: Some(s2.work_item_id),
            stage_fact: StageFact::MainEmbeddedPassed,
            actor_id: "forge-ci".into(),
            evidence_ref: "ev://q24/main-1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 65_000,
        })
        .unwrap();
    let s3 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s2.work_item_id,
            expected_version: s2.version,
            target_state: WorkState::Stage3Rc,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 70_000,
        })
        .unwrap();

    // Resolved authorization_gate (30s wait dwell): work_state remains `stage3_rc`.
    let gate1 = service
        .open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: s3.work_item_id,
            correlation_id: None,
            transition: "stage3_rc->stage4_qa".into(),
            to_state: Some(WorkState::Stage4Qa),
            block_kind: BlockKind::AuthorizationGate,
            rule_id: "gate.owner_signoff".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://q24/rc-signoff".into()),
            resolution: Some("awaiting signoff".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 70_000,
        })
        .unwrap();
    assert_eq!(
        service
            .get_work_item(s3.work_item_id)
            .unwrap()
            .unwrap()
            .work_state,
        WorkState::Stage3Rc
    );
    clock.store(base_ms + 100_000, Ordering::SeqCst);
    service
        .resolve_block_decision(gate1.decision_id, "leonardo", Some("approved".into()))
        .unwrap();

    service
        .record_stage_fact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree1.clone(),
            candidate_commit_oid: None,
            work_item_id: Some(s3.work_item_id),
            stage_fact: StageFact::RcPassed,
            actor_id: "forge-rc-smoke".into(),
            evidence_ref: "ev://q24/rc-1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 105_000,
        })
        .unwrap();
    let s4 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s3.work_item_id,
            expected_version: s3.version,
            target_state: WorkState::Stage4Qa,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 110_000,
        })
        .unwrap();
    service
        .record_stage_fact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree1.clone(),
            candidate_commit_oid: None,
            work_item_id: Some(s4.work_item_id),
            stage_fact: StageFact::Deployed,
            actor_id: "forge-release-publisher".into(),
            evidence_ref: "ev://q24/deploy-1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 120_000,
        })
        .unwrap();

    // Stage-4 QA failure block + DefectRca via production PgDefectDlqStore.
    let qa_fail = service
        .open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: s4.work_item_id,
            correlation_id: None,
            transition: "stage4_qa->done".into(),
            to_state: Some(WorkState::Done),
            block_kind: BlockKind::StageFailure,
            rule_id: "qa.live".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://q24/qa-fail-1".into()),
            resolution: Some("repair escaped bug".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 150_000,
        })
        .unwrap();
    dlq.record_defect_rca(&DefectRca {
        rca_id: Uuid::new_v4(),
        defect_id: None,
        work_item_id: Some(s4.work_item_id),
        transition_block_decision_id: Some(qa_fail.decision_id),
        project_alias: "homelab".into(),
        candidate_tree_sha: Some(tree1),
        what_failed: "Stage-4 canary detected regression".into(),
        introduced_in: "stage0_author".into(),
        discovery_source: "stage4_ui_qa".into(),
        caught_at_stage: DefectStage::Qa,
        expected_catch_stage: DefectStage::Feature,
        defect_codes: vec![DefectCode::Gov03, DefectCode::Tst03],
        escape_root_cause: "missing negative boundary check".into(),
        stage_ratchet_test: "telemetry_0090_views_compute_dora5".into(),
        evidence_artifact_sha256: None,
        created_by: "forge_coding_worker".into(),
    })
    .unwrap();

    // 2. Recovery defect item #2: merged at base+240s, deployed at base+360s (recovers item1 in 240s),
    //    qa_passed at base+365s, settled Done at base+370s.
    let item2 = service
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: Some(s4.work_item_id),
            work_key: Some("Q24-T2".into()),
            work_kind: WorkItemKind::Defect,
            title: "Telemetry Recovery Repair".into(),
            base_rank: 5,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/telemetry/b.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q24-pg16-item2".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 200_000,
        })
        .unwrap()
        .item;
    clock.store(base_ms + 210_000, Ordering::SeqCst);
    let c2 = service
        .claim_next("homelab", "forge_coding_worker", Uuid::new_v4(), Some(600))
        .unwrap()
        .unwrap()
        .item;
    let tree2 = "2".repeat(40);
    let r1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: c2.work_item_id,
            expected_version: c2.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree2.clone()),
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 220_000,
        })
        .unwrap();
    for (fact, ts_ms) in [
        (StageFact::Merged, base_ms + 240_000),
        (StageFact::MainEmbeddedPassed, base_ms + 280_000),
        (StageFact::RcPassed, base_ms + 320_000),
        (StageFact::Deployed, base_ms + 360_000),
        (StageFact::QaPassed, base_ms + 365_000),
    ] {
        service
            .record_stage_fact(RecordStageFactInput {
                project_alias: "homelab".into(),
                visibility_boundary: VisibilityBoundary::Internal,
                candidate_tree_sha: tree2.clone(),
                candidate_commit_oid: None,
                work_item_id: Some(item2.work_item_id),
                stage_fact: fact,
                actor_id: "forge-ci".into(),
                evidence_ref: format!("ev://q24/item2/{}", fact.as_str()),
                artifact_sha256: None,
                correlation_id: None,
                metadata: empty_metadata(),
                now_unix_ms: ts_ms,
            })
            .unwrap();
    }
    let r2 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: r1.work_item_id,
            expected_version: r1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 250_000,
        })
        .unwrap();
    let r3 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: r2.work_item_id,
            expected_version: r2.version,
            target_state: WorkState::Stage3Rc,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 290_000,
        })
        .unwrap();
    let r4 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: r3.work_item_id,
            expected_version: r3.version,
            target_state: WorkState::Stage4Qa,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 330_000,
        })
        .unwrap();
    clock.store(base_ms + 370_000, Ordering::SeqCst);
    service
        .settle_terminal(r4.work_item_id, r4.version, TerminalOutcome::Completed)
        .unwrap();

    // 3. Queued item #3 holding an OPEN authorization_gate block decision.
    let item3 = service
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("Q24-T3".into()),
            work_kind: WorkItemKind::Feature,
            title: "Telemetry Gated Feature 3".into(),
            base_rank: 20,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/telemetry/c.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q24-pg16-item3".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 300_000,
        })
        .unwrap()
        .item;
    let open_gate = service
        .open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: item3.work_item_id,
            correlation_id: None,
            transition: "queued->in_progress".into(),
            to_state: Some(WorkState::InProgress),
            block_kind: BlockKind::AuthorizationGate,
            rule_id: "gate.release_window".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://q24/window".into()),
            resolution: Some("awaiting window".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 300_000,
        })
        .unwrap();

    // Verify DORA-5 view over real PG16 `forge_kernel.dora_metrics_v`.
    let dora = service.read_dora_metrics("homelab").unwrap();
    assert_eq!(dora.deployment_count, 2);
    assert!((dora.deployment_frequency_per_day - 2.0).abs() < 1e-6);
    assert!((dora.lead_time_seconds_avg.unwrap() - 90.0).abs() < 1e-3);
    assert!((dora.lead_time_seconds_p50.unwrap() - 90.0).abs() < 1e-3);
    assert_eq!(dora.failed_deployment_count, 1);
    assert!((dora.change_fail_percentage.unwrap() - 50.0).abs() < 1e-6);
    assert_eq!(dora.recovered_failure_count, 1);
    assert!((dora.failed_deployment_recovery_seconds_avg.unwrap() - 240.0).abs() < 1e-3);
    assert_eq!(dora.rework_deployment_count, 2);
    assert!((dora.deployment_rework_rate_percentage.unwrap() - 100.0).abs() < 1e-6);

    // Verify TOC WIP aging, authorization-gate dwell (all + open-only), and defect escapes.
    let toc_all = service.read_toc_telemetry("homelab", true).unwrap();
    assert_eq!(toc_all.wip_aging.len(), 2); // item1 in stage4_qa, item3 in queued (item2 is Done)
    assert!(toc_all
        .wip_aging
        .iter()
        .all(|w| matches!(w.work_state, WorkState::Queued | WorkState::Stage4Qa)));
    assert_eq!(toc_all.authorization_gate_summary.total_gate_decisions, 2);
    assert_eq!(toc_all.authorization_gate_summary.open_gate_decisions, 1);
    assert_eq!(
        toc_all.authorization_gate_summary.resolved_gate_decisions,
        1
    );
    assert!(toc_all.authorization_gate_summary.total_wait_dwell_seconds >= 30.0);
    assert_eq!(toc_all.authorization_gate_dwell.len(), 2);
    assert_eq!(toc_all.defect_escapes.len(), 2);

    let toc_open = service.read_toc_telemetry("homelab", false).unwrap();
    assert_eq!(toc_open.authorization_gate_dwell.len(), 1);
    assert_eq!(
        toc_open.authorization_gate_dwell[0].decision_id,
        open_gate.decision_id
    );
    assert!(toc_open.authorization_gate_dwell[0].is_open);

    // Verify fail-closed RLS isolation for external boundary and another owner.
    let external_svc = build_service(pg.clone(), VisibilityBoundary::External, Arc::clone(&clock));
    assert_eq!(
        external_svc
            .read_dora_metrics("homelab")
            .unwrap()
            .deployment_count,
        0
    );
    assert!(external_svc
        .read_toc_telemetry("homelab", true)
        .unwrap()
        .wip_aging
        .is_empty());

    let other_owner_pg = PgConfig {
        owner: "other-owner".into(),
        ..pg
    };
    let other_svc = build_service(other_owner_pg, VisibilityBoundary::Internal, clock);
    assert_eq!(
        other_svc
            .read_dora_metrics("homelab")
            .unwrap()
            .deployment_count,
        0
    );
    assert_eq!(
        other_svc
            .read_toc_telemetry("homelab", true)
            .unwrap()
            .authorization_gate_summary
            .total_gate_decisions,
        0
    );
}
