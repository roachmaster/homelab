//! Live backend: reads through a read-only Postgres role (the
//! muse_events pattern), writes through the runner dispatch API — the
//! only write path, translated 1:1. The server holds no authority of
//! its own; the dispatch call carries the configured bearer credential
//! and dispatch grants decide.

use crate::host::read_client::{PostgresReader, ReadClient, ReadRequest};
use crate::{DrivePacketReceipt, McError, McRequest, McResponse, MissionControlPort};
use serde_json::{json, Value};
use std::sync::Arc;

#[derive(Clone)]
pub struct LivePort {
    reads: Arc<dyn ReadClient>,
    dispatch_url: String,
    token: Option<String>,
    http: reqwest::Client,
}

impl LivePort {
    pub fn new(pg_dsn: Option<String>, dispatch_url: String, token: Option<String>) -> Self {
        Self::with_reads(Arc::new(PostgresReader::new(pg_dsn)), dispatch_url, token)
    }

    pub(crate) fn with_reads(
        reads: Arc<dyn ReadClient>,
        dispatch_url: String,
        token: Option<String>,
    ) -> Self {
        Self {
            reads,
            dispatch_url,
            token,
            http: reqwest::Client::new(),
        }
    }

    async fn dispatch(&self, destination: &str, body: Value) -> Result<Value, McError> {
        let token = self.token.as_deref().ok_or_else(|| McError::Unavailable {
            detail: "no dispatch credential configured".into(),
        })?;
        let request_id = body
            .get("request_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let resp = self
            .http
            .post(&self.dispatch_url)
            .header("Authorization", format!("Bearer {token}"))
            .header("Forge-Envelope-Version", "1")
            .header("Forge-Contract-Version", "1")
            .header("Forge-Destination", destination)
            .header("Forge-Request-Id", request_id)
            .json(&body)
            .send()
            .await
            .map_err(|e| McError::Unavailable {
                detail: format!("dispatch send: {e}"),
            })?;
        let status = resp.status();
        let value: Value = resp.json().await.map_err(|e| McError::Unavailable {
            detail: format!("dispatch reply: {e}"),
        })?;
        let event_kind = value.pointer("/event/kind").and_then(Value::as_str);
        let failed = !status.is_success()
            || matches!(event_kind, Some("work_failed" | "drive_packet_failed"))
            || value.get("error").is_some();
        if failed {
            let code = value
                .pointer("/event/code")
                .and_then(Value::as_str)
                .or_else(|| value.get("error").and_then(Value::as_str))
                .unwrap_or("unavailable");
            let reason = value
                .pointer("/event/reason")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if code.contains("result_mismatch") || reason.contains("result_mismatch") {
                return Err(McError::Unavailable {
                    detail: "dispatch result_mismatch: stale base, stale digest, or revoked \
                             grant (indistinguishable until dispatch-digest-diagnosis lands)"
                        .into(),
                });
            }
            return Err(McError::Unavailable {
                detail: format!("dispatch {code}: {reason}"),
            });
        }
        Ok(value)
    }
}

impl MissionControlPort for LivePort {
    async fn execute(&self, request: McRequest) -> Result<McResponse, McError> {
        match request {
            McRequest::WorkGet { task_id } => {
                self.reads.execute(ReadRequest::Work { task_id }).await
            }
            McRequest::WorkflowGet { workflow_id } => {
                self.reads
                    .execute(ReadRequest::Workflow { workflow_id })
                    .await
            }
            McRequest::EventsList { limit } => {
                self.reads.execute(ReadRequest::Events { limit }).await
            }
            McRequest::DoraMetrics(query) => {
                self.reads.execute(ReadRequest::DoraMetrics(query)).await
            }
            McRequest::TocTelemetry(query) => {
                self.reads.execute(ReadRequest::TocTelemetry(query)).await
            }
            McRequest::WorkSubmit(submit) => {
                let request_id = uuid::Uuid::new_v4().to_string();
                let value = self
                    .dispatch(
                        crate::WORK_SUBMIT_DESTINATION,
                        submit.dispatch_body(&request_id),
                    )
                    .await?;
                let task_id = value
                    .pointer("/event/task_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| McError::Unavailable {
                        detail: "dispatch work_submit reply carries no event.task_id".into(),
                    })?
                    .to_owned();
                Ok(McResponse::Submitted { task_id })
            }
            McRequest::WorkCancel {
                project_alias,
                task_id,
                expected_revision,
            } => {
                let body = json!({
                    "kind": "work_cancel",
                    "request_id": uuid::Uuid::new_v4().to_string(),
                    "project_alias": project_alias,
                    "task_id": task_id,
                    "expected_revision": expected_revision,
                    "idempotency_key": uuid::Uuid::new_v4().to_string(),
                });
                self.dispatch("ide.work.cancel", body).await?;
                Ok(McResponse::Cancelled { task_id })
            }
            McRequest::Decide(decide) => {
                let body = decide.dispatch_body(&uuid::Uuid::new_v4().to_string());
                self.dispatch("ide.work.plan.decide", body).await?;
                Ok(McResponse::Decided {
                    task_id: decide.task_id,
                })
            }
            McRequest::DrivePacketNotify(notify) => {
                let request_id = uuid::Uuid::new_v4().to_string();
                let value = self
                    .dispatch(
                        crate::DRIVE_PACKET_NOTIFY_DESTINATION,
                        notify.dispatch_body(&request_id),
                    )
                    .await?;
                let req_field = |ptr: &str| -> Result<String, McError> {
                    value
                        .pointer(ptr)
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .ok_or_else(|| McError::Unavailable {
                            detail: format!("dispatch drive_packet_notify reply missing {ptr}"),
                        })
                };
                let sequence = value
                    .pointer("/event/sequence")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| McError::Unavailable {
                        detail: "dispatch drive_packet_notify reply missing /event/sequence".into(),
                    })?;
                Ok(McResponse::DrivePacketNotified(DrivePacketReceipt {
                    correlation_id: req_field("/event/correlation_id")?,
                    sub_event_id: req_field("/event/sub_event_id")?,
                    project_alias: req_field("/event/project_alias")?,
                    packet_kind: req_field("/event/packet_kind")?,
                    current_stage: req_field("/event/current_stage")?,
                    assigned_queue: req_field("/event/assigned_queue")?,
                    manifest_sha256: req_field("/event/manifest_sha256")?,
                    status: req_field("/event/status")?,
                    sequence,
                }))
            }
        }
    }
}
