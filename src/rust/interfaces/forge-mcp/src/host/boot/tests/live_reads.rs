//! Exercises the live server boot path with the database read port substituted.

use crate::host::boot::{assemble_with_reads, Config};
use crate::host::{ReadClient, ReadFuture, ReadRequest};
use crate::{
    DoraMetricsQuery, DoraMetricsView, McError, McRequest, McResponse,
    TocAuthorizationGateSummaryView, TocTelemetryQuery, TocTelemetryView, WorkView,
};
use forge_core::provider::InstanceProvider;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct ReadDouble(Mutex<Vec<ReadRequest>>);

impl ReadClient for ReadDouble {
    fn execute(&self, request: ReadRequest) -> ReadFuture<'_> {
        Box::pin(async move {
            let outcome = match &request {
                ReadRequest::Work { task_id } => Ok(McResponse::Work(WorkView {
                    task_id: task_id.clone(),
                    status: "queued".into(),
                    agent_profile: "codex".into(),
                    base_revision: "fixture".into(),
                })),
                ReadRequest::Events { .. } => Ok(McResponse::Events(Vec::new())),
                ReadRequest::Workflow { workflow_id } => Err(McError::NotFound {
                    what: workflow_id.clone(),
                }),
                ReadRequest::DoraMetrics(q) => Ok(McResponse::DoraMetrics(DoraMetricsView::empty(
                    q.owner_id.clone(),
                    q.project_alias.clone(),
                ))),
                ReadRequest::TocTelemetry(q) => Ok(McResponse::TocTelemetry(TocTelemetryView {
                    owner_id: q.owner_id.clone(),
                    project_alias: q.project_alias.clone(),
                    wip_aging: vec![],
                    authorization_gate_summary: TocAuthorizationGateSummaryView::empty(
                        q.owner_id.clone(),
                        q.project_alias.clone(),
                    ),
                    authorization_gate_dwell: vec![],
                    defect_escapes: vec![],
                })),
            };
            self.0.lock().unwrap().push(request);
            outcome
        })
    }
}

#[tokio::test]
async fn boot_injects_reads_into_the_live_mcp_server() {
    let double = Arc::new(ReadDouble::default());
    let host = assemble_with_reads(
        Config {
            pg_dsn: Some("unselected database config".into()),
            token: None,
            ..Config::default()
        },
        double.clone(),
    )
    .unwrap();
    let server = host.acquire().unwrap();
    assert!(double.0.lock().unwrap().is_empty());
    assert!(matches!(
        server.execute(McRequest::WorkGet { task_id: "work".into() }).await,
        Ok(McResponse::Work(view)) if view.task_id == "work" && view.status == "queued"
    ));
    assert!(matches!(
        server.execute(McRequest::EventsList { limit: 17 }).await,
        Ok(McResponse::Events(events)) if events.is_empty()
    ));
    assert!(matches!(
        server.execute(McRequest::WorkflowGet { workflow_id: "missing".into() }).await,
        Err(McError::NotFound { what }) if what == "missing"
    ));
    let dq = DoraMetricsQuery {
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        visibility_boundary: "internal".into(),
    };
    assert!(matches!(
        server.execute(McRequest::DoraMetrics(dq.clone())).await,
        Ok(McResponse::DoraMetrics(v)) if v.deployment_count == 0
    ));
    let tq = TocTelemetryQuery {
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        visibility_boundary: "internal".into(),
        include_resolved_gates: false,
    };
    assert!(matches!(
        server.execute(McRequest::TocTelemetry(tq.clone())).await,
        Ok(McResponse::TocTelemetry(v)) if v.authorization_gate_summary.total_gate_decisions == 0
    ));
    assert_eq!(
        *double.0.lock().unwrap(),
        [
            ReadRequest::Work {
                task_id: "work".into()
            },
            ReadRequest::Events { limit: 17 },
            ReadRequest::Workflow {
                workflow_id: "missing".into()
            },
            ReadRequest::DoraMetrics(dq),
            ReadRequest::TocTelemetry(tq),
        ]
    );
}
