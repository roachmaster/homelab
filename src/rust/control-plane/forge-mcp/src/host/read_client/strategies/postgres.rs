//! Native PostgreSQL reads for Mission Control tasks, workflows, and events.

use crate::host::read_client::{ReadClient, ReadFuture, ReadRequest};
use crate::{EventView, McError, McResponse, WorkView, WorkflowView};

pub(crate) struct PostgresReader {
    pg_dsn: Option<String>,
}

impl PostgresReader {
    pub(crate) fn new(pg_dsn: Option<String>) -> Self {
        Self { pg_dsn }
    }

    async fn pg(&self) -> Result<tokio_postgres::Client, McError> {
        let dsn = self.pg_dsn.as_deref().ok_or_else(|| McError::Unavailable {
            detail: "no Postgres DSN configured for reads".into(),
        })?;
        let failure = |error| McError::Unavailable {
            detail: format!("postgres connect: {error}"),
        };
        let config: tokio_postgres::Config = dsn.parse().map_err(failure)?;
        let (client, connection) = forge_postgres::open_native_session(&config)
            .await
            .map_err(failure)?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(client)
    }
}

impl ReadClient for PostgresReader {
    fn execute(&self, request: ReadRequest) -> ReadFuture<'_> {
        Box::pin(async move {
            match request {
                ReadRequest::Work { task_id } => {
                    let client = self.pg().await?;
                    let rows = client
                        .query(
                            "SELECT id::text, status, agent_profile, base_revision \
                         FROM forge_agent.coding_tasks WHERE id::text = $1",
                            &[&task_id],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("work_get: {e}"),
                        })?;
                    let row = rows.into_iter().next().ok_or(McError::NotFound {
                        what: format!("task {task_id}"),
                    })?;
                    Ok(McResponse::Work(WorkView {
                        task_id: row.get(0),
                        status: row.get(1),
                        agent_profile: row.get(2),
                        base_revision: row.get(3),
                    }))
                }
                ReadRequest::Workflow { workflow_id } => {
                    let client = self.pg().await?;
                    // External (muse-db) workflows carry an explicit phase.
                    let rows = client
                        .query(
                            "SELECT phase, enabled FROM forge_external_workflow.workflows \
                         WHERE workflow_id::text = $1",
                            &[&workflow_id],
                        )
                        .await
                        .unwrap_or_default();
                    if let Some(row) = rows.into_iter().next() {
                        return Ok(McResponse::Workflow(WorkflowView {
                            workflow_id,
                            phase: row.get(0),
                            enabled: row.get(1),
                        }));
                    }
                    // Native workflows: the phase column is authoritative
                    // (the snapshot JSONB carries no phase key).
                    let rows = client
                        .query(
                            "SELECT phase, enabled FROM forge_agent.coding_workflows \
                         WHERE workflow_id::text = $1",
                            &[&workflow_id],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("workflow_get: {e}"),
                        })?;
                    let row = rows.into_iter().next().ok_or(McError::NotFound {
                        what: format!("workflow {workflow_id}"),
                    })?;
                    Ok(McResponse::Workflow(WorkflowView {
                        workflow_id,
                        phase: row
                            .get::<_, Option<String>>(0)
                            .unwrap_or_else(|| "unknown".into()),
                        enabled: row.get(1),
                    }))
                }
                ReadRequest::Events { limit } => {
                    let client = self.pg().await?;
                    let rows = client
                        .query(
                            "SELECT sequence, event_kind, task_id::text \
                         FROM forge_agent.coding_events ORDER BY sequence DESC LIMIT $1",
                            &[&(limit as i64)],
                        )
                        .await
                        .map_err(|e| McError::Unavailable {
                            detail: format!("events_list: {e}"),
                        })?;
                    let events = rows
                        .iter()
                        .map(|row| EventView {
                            sequence: row.get::<_, i64>(0) as u64,
                            kind: row.get(1),
                            task_id: row.get(2),
                        })
                        .collect();
                    Ok(McResponse::Events(events))
                }
            }
        })
    }
}
