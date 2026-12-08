//! Exercises the live server boot path with the database read port substituted.

use crate::host::boot::{assemble_with_reads, Config};
use crate::host::{ReadClient, ReadFuture, ReadRequest};
use crate::{McError, McRequest, McResponse, WorkView};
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
        ]
    );
}
