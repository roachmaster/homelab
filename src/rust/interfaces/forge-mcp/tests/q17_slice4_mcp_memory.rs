#![cfg(feature = "test-doubles")]
//! Q17 Slice 4 behavioral tests for `forge_mcp::boot::memory` (`FakePort` & `register`).

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_mcp::boot::memory::{register, FakePort, MemorySeed};
use forge_mcp::contract::{
    Decide, DoraMetricsQuery, DoraMetricsView, DrivePacketKind, DrivePacketNotify, EventView,
    McError, McRequest, McResponse, TocAuthorizationGateDwellView,
    TocAuthorizationGateSummaryView, TocTelemetryQuery, TocTelemetryView, WorkSubmit, WorkView,
    WorkflowView,
};

#[test]
fn fake_port_registers_freezes_and_handles_every_mission_control_request_variant() {
    let port = FakePort::new();
    port.seed_work(WorkView {
        task_id: "task-1".into(),
        status: "running".into(),
        agent_profile: "agy".into(),
        base_revision: "a".repeat(40),
    });
    port.seed_workflow(WorkflowView {
        workflow_id: "wf-1".into(),
        phase: "implement".into(),
        enabled: true,
    });
    port.seed_event(EventView {
        sequence: 1,
        kind: "queued".into(),
        task_id: Some("task-1".into()),
    });
    port.seed_event(EventView {
        sequence: 2,
        kind: "started".into(),
        task_id: Some("task-1".into()),
    });
    port.seed_dora_metrics(DoraMetricsView {
        deployment_count: 3,
        ..DoraMetricsView::empty("owner-1", "homelab")
    });
    port.seed_toc_telemetry(TocTelemetryView {
        owner_id: "owner-1".into(),
        project_alias: "homelab".into(),
        wip_aging: Vec::new(),
        authorization_gate_summary: TocAuthorizationGateSummaryView::empty("owner-1", "homelab"),
        authorization_gate_dwell: vec![
            TocAuthorizationGateDwellView {
                decision_id: "d-open".into(),
                owner_id: "owner-1".into(),
                project_alias: "homelab".into(),
                work_item_id: "w-1".into(),
                transition: "feature->main".into(),
                rule_id: "r1".into(),
                policy_version: "v1".into(),
                blocked_at_unix_ms: 1000,
                resolved_at_unix_ms: None,
                is_open: true,
                wait_dwell_seconds: 12.0,
            },
            TocAuthorizationGateDwellView {
                decision_id: "d-closed".into(),
                owner_id: "owner-1".into(),
                project_alias: "homelab".into(),
                work_item_id: "w-2".into(),
                transition: "feature->main".into(),
                rule_id: "r1".into(),
                policy_version: "v1".into(),
                blocked_at_unix_ms: 1000,
                resolved_at_unix_ms: Some(2000),
                is_open: false,
                wait_dwell_seconds: 1.0,
            },
        ],
        defect_escapes: Vec::new(),
    });

    let frozen = Registry::new()
        .register(register(MemorySeed { port }).expect("register memory"))
        .expect("group")
        .freeze()
        .expect("freeze");
    let ((), factories) = frozen.into_factories();
    let client = factories.mission_control.create().expect("create client");

    // WorkGet hit & miss
    assert!(matches!(
        client.execute(McRequest::WorkGet { task_id: "task-1".into() }).unwrap(),
        McResponse::Work(w) if w.status == "running"
    ));
    assert!(matches!(
        client.execute(McRequest::WorkGet { task_id: "missing".into() }),
        Err(McError::NotFound { .. })
    ));

    // WorkflowGet hit & miss
    assert!(matches!(
        client.execute(McRequest::WorkflowGet { workflow_id: "wf-1".into() }).unwrap(),
        McResponse::Workflow(wf) if wf.enabled
    ));
    assert!(matches!(
        client.execute(McRequest::WorkflowGet { workflow_id: "missing".into() }),
        Err(McError::NotFound { .. })
    ));

    // EventsList honors limit
    assert!(matches!(
        client.execute(McRequest::EventsList { limit: 1 }).unwrap(),
        McResponse::Events(evs) if evs.len() == 1 && evs[0].sequence == 1
    ));

    // WorkSubmit, WorkCancel, Decide
    assert_eq!(
        client
            .execute(McRequest::WorkSubmit(Box::new(WorkSubmit {
                project_alias: "homelab".into(),
                base_revision: "a".repeat(40),
                agent_profile: "agy".into(),
                prompt: "p".into(),
                acceptance_criteria: "ac".into(),
                idempotency_key: "k1".into(),
                workflow_policy_digest: "b".repeat(64),
            })))
            .unwrap(),
        McResponse::Submitted {
            task_id: "task-k1".into()
        }
    );
    assert_eq!(
        client
            .execute(McRequest::WorkCancel {
                project_alias: "homelab".into(),
                task_id: "task-1".into(),
                expected_revision: 2,
            })
            .unwrap(),
        McResponse::Cancelled {
            task_id: "task-1".into()
        }
    );
    assert_eq!(
        client
            .execute(McRequest::Decide(Box::new(Decide {
                project_alias: "homelab".into(),
                task_id: "task-1".into(),
                expected_revision: 2,
                plan_attempt_id: "att-1".into(),
                plan_sha256: "c".repeat(64),
                agent_profile: "agy".into(),
                approve: true,
                note: "lgtm".into(),
                idempotency_key: "dec-1".into(),
            })))
            .unwrap(),
        McResponse::Decided {
            task_id: "task-1".into()
        }
    );

    // DrivePacketNotify
    let receipt = client
        .execute(McRequest::DrivePacketNotify(Box::new(DrivePacketNotify {
            project_alias: "homelab".into(),
            packet_kind: DrivePacketKind::PullRequest,
            drive_folder_path: "ide/p1".into(),
            drive_folder_id: None,
            patch_file_name: Some("p.patch".into()),
            bundle_file_name: None,
            manifest_file_name: None,
            packet_sha256: "d".repeat(64),
            base_revision: Some("a".repeat(40)),
            target_branch: Some("main".into()),
            summary: "test".into(),
            idempotency_key: "dp-1".into(),
        })))
        .unwrap();
    assert!(matches!(
        receipt,
        McResponse::DrivePacketNotified(r) if r.correlation_id == "corr-dp-1" && r.status == "queued"
    ));

    // DoraMetrics seeded & default-empty fallback
    assert!(matches!(
        client
            .execute(McRequest::DoraMetrics(DoraMetricsQuery {
                owner_id: "owner-1".into(),
                project_alias: "homelab".into(),
                visibility_boundary: "internal".into(),
            }))
            .unwrap(),
        McResponse::DoraMetrics(v) if v.deployment_count == 3
    ));
    assert!(matches!(
        client
            .execute(McRequest::DoraMetrics(DoraMetricsQuery {
                owner_id: "other".into(),
                project_alias: "homelab".into(),
                visibility_boundary: "internal".into(),
            }))
            .unwrap(),
        McResponse::DoraMetrics(v) if v.deployment_count == 0
    ));

    // TocTelemetry seeded (include_resolved_gates true vs false) & default-empty fallback
    assert!(matches!(
        client
            .execute(McRequest::TocTelemetry(TocTelemetryQuery {
                owner_id: "owner-1".into(),
                project_alias: "homelab".into(),
                visibility_boundary: "internal".into(),
                include_resolved_gates: true,
            }))
            .unwrap(),
        McResponse::TocTelemetry(v) if v.authorization_gate_dwell.len() == 2
    ));
    assert!(matches!(
        client
            .execute(McRequest::TocTelemetry(TocTelemetryQuery {
                owner_id: "owner-1".into(),
                project_alias: "homelab".into(),
                visibility_boundary: "internal".into(),
                include_resolved_gates: false,
            }))
            .unwrap(),
        McResponse::TocTelemetry(v) if v.authorization_gate_dwell.len() == 1 && v.authorization_gate_dwell[0].is_open
    ));
    assert!(matches!(
        client
            .execute(McRequest::TocTelemetry(TocTelemetryQuery {
                owner_id: "other".into(),
                project_alias: "homelab".into(),
                visibility_boundary: "internal".into(),
                include_resolved_gates: true,
            }))
            .unwrap(),
        McResponse::TocTelemetry(v) if v.authorization_gate_dwell.is_empty()
    ));
}
