//! Cross-crate Stage-2 disposable PostgreSQL 16 integration proof for the
//! Q24 `0090` DORA-5 and TOC telemetry CLI & MCP views.
//!
//! Seeding discipline (prereq-2 ratchet): every row is seeded ONLY through
//! production registrars (`register_work_queue_store` + `register_service_with_clock`,
//! `PgDefectDlqStore`, and idempotent `enroll_kernel_principals`). Zero raw
//! SQL INSERT/UPDATE seed shortcuts are permitted.

use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider};
use forge_mcp::host::boot::{assemble, Config as McpHostConfig};
use forge_mcp::host::cli::{run_telemetry_command, BackendMode, OutputFormat};
use forge_mcp::{
    parse_tool_call, response_to_json, McRequest, McResponse, DORA_METRICS_TOOL, TOC_TELEMETRY_TOOL,
};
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
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use uuid::Uuid;

#[test]
fn cli_and_mcp_telemetry_views_match_0090_schema_seeded_only_via_production_registrars() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let base_ms = now_ms - 600_000;
    let clock = Arc::new(AtomicI64::new(base_ms));
    let clock_clone = Arc::clone(&clock);

    let pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_coding_worker".into(),
        ..PgConfig::new("mission-control")
    };
    let work_cfg = WorkQueueConfig::new("mission-control", BTreeSet::from(["homelab".to_owned()]));
    let frozen = Registry::new()
        .register(register_work_queue_store(pg.clone(), VisibilityBoundary::Internal).unwrap())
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
        .expect("production WorkQueue registrars must freeze");
    let (((), pg_factory), svc_factory) = frozen.into_factories();
    let store = pg_factory.create().unwrap();
    let service = svc_factory.build(store).unwrap();
    let dlq = PgDefectDlqStore::new(pg);

    // Seed Item 1 through production registrars: feature -> resolved authorization_gate -> deploy -> QA failure + DefectRca.
    let item1 = service
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("Q24-E2E-1".into()),
            work_kind: WorkItemKind::Feature,
            title: "E2E Feature 1".into(),
            base_rank: 10,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/e2e/a.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q24-e2e-item1".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms,
        })
        .unwrap()
        .item;
    clock.store(base_ms + 10_000, Ordering::SeqCst);
    let c1 = service
        .claim_next("homelab", "forge_coding_worker", Uuid::new_v4(), Some(600))
        .unwrap()
        .unwrap()
        .item;
    let tree1 = "a".repeat(40);
    let s1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: c1.work_item_id,
            expected_version: c1.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree1.clone()),
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 30_000,
        })
        .unwrap();
    service
        .record_stage_fact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree1.clone(),
            candidate_commit_oid: None,
            work_item_id: Some(item1.work_item_id),
            stage_fact: StageFact::Merged,
            actor_id: "forge-ci".into(),
            evidence_ref: "ev://e2e/merged-1".into(),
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
            work_item_id: Some(item1.work_item_id),
            stage_fact: StageFact::MainEmbeddedPassed,
            actor_id: "forge-ci".into(),
            evidence_ref: "ev://e2e/main-1".into(),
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
    let resolved_gate = service
        .open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: s3.work_item_id,
            correlation_id: None,
            transition: "stage3_rc->stage4_qa".into(),
            to_state: Some(WorkState::Stage4Qa),
            block_kind: BlockKind::AuthorizationGate,
            rule_id: "gate.release".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://e2e/gate-1".into()),
            resolution: Some("awaiting signoff".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 70_000,
        })
        .unwrap();
    clock.store(base_ms + 100_000, Ordering::SeqCst);
    service
        .resolve_block_decision(
            resolved_gate.decision_id,
            "leonardo",
            Some("approved".into()),
        )
        .unwrap();
    service
        .record_stage_fact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: tree1.clone(),
            candidate_commit_oid: None,
            work_item_id: Some(item1.work_item_id),
            stage_fact: StageFact::RcPassed,
            actor_id: "forge-rc-smoke".into(),
            evidence_ref: "ev://e2e/rc-1".into(),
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
            work_item_id: Some(item1.work_item_id),
            stage_fact: StageFact::Deployed,
            actor_id: "forge-release-publisher".into(),
            evidence_ref: "ev://e2e/deploy-1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 120_000,
        })
        .unwrap();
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
            evidence_ref: Some("ev://e2e/qa-fail".into()),
            resolution: Some("fix escaped defect".into()),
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
        what_failed: "E2E QA detected regression".into(),
        introduced_in: "stage0_author".into(),
        discovery_source: "stage4_ui_qa".into(),
        caught_at_stage: DefectStage::Qa,
        expected_catch_stage: DefectStage::Feature,
        defect_codes: vec![DefectCode::Gov03, DefectCode::Tst04],
        escape_root_cause: "missing stage1 negative test".into(),
        stage_ratchet_test: "cli_and_mcp_telemetry_views_match_0090_schema".into(),
        evidence_artifact_sha256: None,
        created_by: "forge_coding_worker".into(),
    })
    .unwrap();

    // Seed Item 2: recovery defect completing full pipeline to Done.
    let item2 = service
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: Some(s4.work_item_id),
            work_key: Some("Q24-E2E-2".into()),
            work_kind: WorkItemKind::Defect,
            title: "E2E Recovery Repair".into(),
            base_rank: 5,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/e2e/b.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q24-e2e-item2".into()),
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
    let tree2 = "b".repeat(40);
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
    for (fact, ts) in [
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
                evidence_ref: format!("ev://e2e/item2/{}", fact.as_str()),
                artifact_sha256: None,
                correlation_id: None,
                metadata: empty_metadata(),
                now_unix_ms: ts,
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

    // Seed Item 3: queued item with an OPEN authorization_gate decision.
    let item3 = service
        .enqueue_backlog(BacklogEnqueueInput {
            work_item_id: None,
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            parent_work_item_id: None,
            work_key: Some("Q24-E2E-3".into()),
            work_kind: WorkItemKind::Feature,
            title: "E2E Gated Feature 3".into(),
            base_rank: 20,
            required_capability: "coding.task.execute".into(),
            touched_files: vec!["src/e2e/c.rs".into()],
            explicit_dependencies: vec![],
            policy_digest: None,
            idempotency_key: Some("q24-e2e-item3".into()),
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
            rule_id: "gate.window".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://e2e/window".into()),
            resolution: Some("awaiting window".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 300_000,
        })
        .unwrap();

    let dsn = format!(
        "host={} dbname=forge_agent user=forge_coding_worker",
        cluster.root.display()
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        // 1. MCP surface assembled through production forge_mcp::host::boot::assemble
        let host = assemble(McpHostConfig {
            pg_dsn: Some(dsn.clone()),
            dispatch_url: "http://127.0.0.1:18083/v1/dispatch".into(),
            token: None,
            require_mission_control: false,
        })
        .unwrap();
        let server = host.acquire().unwrap();

        let dora_req = parse_tool_call(
            DORA_METRICS_TOOL,
            &json!({"owner_id": "mission-control", "project_alias": "homelab"}),
        )
        .unwrap();
        let McResponse::DoraMetrics(mcp_dora) = server.execute(dora_req.clone()).await.unwrap()
        else {
            panic!("expected DoraMetrics");
        };
        assert_eq!(mcp_dora.deployment_count, 2);
        assert_eq!(mcp_dora.failed_deployment_count, 1);
        assert!((mcp_dora.change_fail_percentage.unwrap() - 50.0).abs() < 1e-6);
        assert_eq!(mcp_dora.recovered_failure_count, 1);
        assert!((mcp_dora.failed_deployment_recovery_seconds_avg.unwrap() - 240.0).abs() < 1e-3);
        assert_eq!(mcp_dora.rework_deployment_count, 2);

        let toc_req = parse_tool_call(
            TOC_TELEMETRY_TOOL,
            &json!({
                "owner_id": "mission-control",
                "project_alias": "homelab",
                "include_resolved_gates": false
            }),
        )
        .unwrap();
        let McResponse::TocTelemetry(mcp_toc) = server.execute(toc_req.clone()).await.unwrap()
        else {
            panic!("expected TocTelemetry");
        };
        assert_eq!(mcp_toc.authorization_gate_summary.total_gate_decisions, 2);
        assert_eq!(mcp_toc.authorization_gate_summary.open_gate_decisions, 1);
        assert_eq!(
            mcp_toc.authorization_gate_summary.resolved_gate_decisions,
            1
        );
        assert_eq!(mcp_toc.authorization_gate_dwell.len(), 1);
        assert_eq!(
            mcp_toc.authorization_gate_dwell[0].decision_id,
            open_gate.decision_id.to_string()
        );
        assert!(mcp_toc
            .wip_aging
            .iter()
            .all(|w| w.work_state != "authorization_wait"));
        assert_eq!(mcp_toc.defect_escapes.len(), 2);

        // 2. CLI surface (`forge-mcp-host dora-metrics` / `toc-telemetry`) over live PG16 DSN
        let cli_dora_raw = run_telemetry_command(
            dora_req,
            Some(dsn.clone()),
            BackendMode::Live,
            OutputFormat::Json,
        )
        .await
        .unwrap();
        let cli_dora_json: Value = serde_json::from_str(&cli_dora_raw).unwrap();
        assert_eq!(
            cli_dora_json["dora_metrics"]["deployment_count"],
            response_to_json(&McResponse::DoraMetrics(mcp_dora))["dora_metrics"]
                ["deployment_count"]
        );

        let cli_toc_raw = run_telemetry_command(
            toc_req,
            Some(dsn.clone()),
            BackendMode::Live,
            OutputFormat::Json,
        )
        .await
        .unwrap();
        let cli_toc_json: Value = serde_json::from_str(&cli_toc_raw).unwrap();
        assert_eq!(
            cli_toc_json["toc_telemetry"]["authorization_gate_summary"]["open_gate_decisions"],
            json!(1)
        );
        assert_eq!(
            cli_toc_json["toc_telemetry"]["authorization_gate_dwell"][0]["decision_id"],
            json!(open_gate.decision_id.to_string())
        );

        // 3. RLS boundary isolation through live MCP surface
        let ext_dora = server
            .execute(McRequest::DoraMetrics(forge_mcp::DoraMetricsQuery {
                owner_id: "mission-control".into(),
                project_alias: "homelab".into(),
                visibility_boundary: "external".into(),
            }))
            .await
            .unwrap();
        assert!(matches!(
            ext_dora,
            McResponse::DoraMetrics(v) if v.deployment_count == 0
        ));
    });
}
