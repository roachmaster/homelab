//! Live backend: reads through a read-only Postgres role (the
//! muse_events pattern), writes through the runner dispatch API — the
//! only write path, translated 1:1. The server holds no authority of
//! its own; the dispatch call carries the configured bearer credential
//! and dispatch grants decide.

use crate::read_client::{PostgresReader, ReadClient, ReadRequest};
use forge_mcp::{McError, McRequest, McResponse, MissionControlPort};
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
        // Dispatch reports domain rejections as a non-2xx status with
        // a work_failed envelope ({code, reason?}); a bare {"error"}
        // body is the correlation-less form. Either is a failure -
        // never a success with an empty receipt.
        let failed = !status.is_success()
            || value.pointer("/event/kind").and_then(Value::as_str) == Some("work_failed")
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
            // result_mismatch is deliberately NOT collapsed further:
            // until the dispatch contract distinguishes stale base /
            // stale digest / revoked grant (dispatch-digest-diagnosis
            // defect), the detail names all three rather than guessing.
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
            McRequest::WorkSubmit(submit) => {
                let request_id = uuid::Uuid::new_v4().to_string();
                let value = self
                    .dispatch(
                        forge_mcp::WORK_SUBMIT_DESTINATION,
                        submit.dispatch_body(&request_id),
                    )
                    .await?;
                // The reply envelope is {event: {kind: work_submitted,
                // task_id, ...}} - the receipt fields live under event.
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
                // The runner's plan-decide contract (work_api.decode):
                // kind work_plan_decide, decision resume|revise, and
                // the plan identity (attempt + digest) the decision
                // binds to - a body missing any of these is a 400.
                let body = json!({
                    "kind": "work_plan_decide",
                    "request_id": uuid::Uuid::new_v4().to_string(),
                    "project_alias": decide.project_alias,
                    "task_id": decide.task_id,
                    "expected_revision": decide.expected_revision,
                    "plan_attempt_id": decide.plan_attempt_id,
                    "plan_sha256": decide.plan_sha256,
                    "decision": if decide.approve { "resume" } else { "revise" },
                    "agent_profile": decide.agent_profile,
                    "idempotency_key": decide.idempotency_key,
                });
                self.dispatch("ide.work.plan.decide", body).await?;
                Ok(McResponse::Decided {
                    task_id: decide.task_id,
                })
            }
        }
    }
}
