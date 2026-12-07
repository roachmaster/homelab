//! Run the real MCP tool and receipt admission over a scripted runner client.

#[allow(dead_code)]
#[path = "../../../control-plane/forge-mcp/src/db/tests/support/mod.rs"]
mod support;

use forge_core::io_client::IoClient;
use forge_mcp::WORK_SUBMIT_TOOL;
use forge_mcp::db::{
    app::McpApp,
    auth::Principal,
    backend::{QueryOutcome, ToolError},
    config::TaskSubmitConfig,
    task_read::TaskRead,
    SubmitRequest, SubmitResponse, SubmitTransportError,
};
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

const FEATURE: &str =
    include_str!("../../../control-plane/forge-mcp/src/db/features/task_submission.feature");
const SUBJECT: &str = "static:0123456789ab";
const TASK: &str = "ef9990ba-a143-4807-9fa3-c8c0302bc601";
const UNCERTAIN: &str = "runner receipt unavailable. Retry with the same idempotency key";

struct NoReads;

impl IoClient for NoReads {
    type Request = TaskRead;
    type Response = QueryOutcome;
    type Error = ToolError;

    fn execute(&self, request: TaskRead) -> Result<QueryOutcome, ToolError> {
        panic!("submission attempted an unexpected task read: {request:?}");
    }
}

enum Reply {
    Accepted,
    Unavailable,
    Conflict,
    WrongIdentity,
}

#[derive(Default)]
struct Runner(Mutex<(VecDeque<Reply>, Vec<Value>)>);

impl IoClient for Runner {
    type Request = SubmitRequest;
    type Response = SubmitResponse;
    type Error = SubmitTransportError;

    fn execute(&self, request: SubmitRequest) -> Result<SubmitResponse, SubmitTransportError> {
        let body: Value = serde_json::from_slice(&request.body).expect("typed runner payload");
        assert_eq!(body["request_id"], request.request_id);
        assert_eq!(body["kind"], "work_submit");
        assert_eq!(body["mode"], "plan");
        assert_eq!(body["project_alias"], "homelab");
        assert_eq!(body["agent_profile"], "planner");
        let mut script = self.0.lock().unwrap();
        script.1.push(body);
        match script.0.pop_front().expect("unexpected runner dispatch") {
            Reply::Unavailable => Err(SubmitTransportError::Unavailable),
            Reply::Conflict => Ok(SubmitResponse {
                status: 409,
                body: vec![],
            }),
            reply => {
                let request_id = if matches!(reply, Reply::WrongIdentity) {
                    "different-request"
                } else {
                    &request.request_id
                };
                let receipt = json!({
                    "protocol_version": 1,
                    "event": {
                        "task_id": TASK,
                        "kind": "work_submitted",
                        "request_id": request_id,
                        "project_alias": "homelab",
                        "revision": 1,
                        "status": "queued",
                        "recipe_digest": "c".repeat(64)
                    }
                });
                Ok(SubmitResponse {
                    status: 202,
                    body: serde_json::to_vec(&receipt).unwrap(),
                })
            }
        }
    }
}

#[derive(Default)]
struct World {
    app: Option<McpApp>,
    caller: Option<Principal>,
    runner: Arc<Runner>,
    replies: Vec<Value>,
}

impl World {
    fn prepare(
        &mut self,
        granted: bool,
        replies: impl IntoIterator<Item = Reply>,
    ) -> Result<(), String> {
        let config = TaskSubmitConfig::load(&json!({
            "dispatch_url": "http://127.0.0.1:9/v1/dispatch",
            "credential_file": "/nonexistent/forge-mcp-test-credential",
            "grants": [{"subject": SUBJECT, "project_alias": "homelab", "agent_profile": "planner"}]
        }))?;
        self.runner.0.lock().unwrap().0.extend(replies);
        self.app = Some(
            support::app_with_submit(Arc::new(NoReads), Some(config))
                .with_task_submission_client(self.runner.clone()),
        );
        let mut principal = support::principal(true);
        principal.subject = Some(
            if granted {
                SUBJECT
            } else {
                "static:ffffffffffff"
            }
            .into(),
        );
        self.caller = Some(principal);
        Ok(())
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<(), String> {
        let id = self.replies.len() + 1;
        let response = self
            .app
            .as_ref()
            .unwrap()
            .handle_rpc(
                &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
                self.caller.as_ref().unwrap(),
            )
            .ok_or("expected MCP reply")?;
        ensure(response["id"] == id, "response lost JSON-RPC correlation")?;
        self.replies.push(response["result"].clone());
        Ok(())
    }

    fn submit(&mut self) -> Result<(), String> {
        self.rpc(
            "tools/call",
            json!({
                "name": WORK_SUBMIT_TOOL,
                "arguments": {
                    "project_alias": "homelab",
                    "base_revision": "a".repeat(40),
                    "agent_profile": "planner",
                    "prompt": "Plan a repair",
                    "acceptance_criteria": "Preserve the previous evidence",
                    "idempotency_key": "fixture-submission",
                    "workflow_policy_digest": "b".repeat(64),
                    "view": "structured"
                }
            }),
        )
    }

    fn assert_dispatches(&self, count: usize) -> Result<(), String> {
        let script = self.runner.0.lock().unwrap();
        ensure(
            script.0.is_empty() && script.1.len() == count,
            "unexpected runner calls",
        )
    }
}

fn is_queued(reply: &Value) -> bool {
    reply["isError"] == false
        && reply["structuredContent"]
            == json!({"task_id": TASK, "status": "queued", "event": "queued", "sequence": 1})
}

fn is_error(reply: &Value, text: &str) -> bool {
    reply["isError"] == true
        && reply["content"][0]["text"] == text
        && reply.get("structuredContent").is_none()
}

#[test]
fn mcp_submission_saga_boundary() {
    let steps = Steps::<World>::new()
        .given(
            "the authenticated caller can submit work for the selected project and profile",
            |w, _| w.prepare(true, [Reply::Accepted]),
        )
        .given(
            "the authenticated reader can access read tools but has no submission grant",
            |w, _| w.prepare(false, []),
        )
        .given(
            "the runner transport can lose the first receipt and return the second",
            |w, _| w.prepare(true, [Reply::Unavailable, Reply::Accepted]),
        )
        .given(
            "the runner can report a conflict for the requested submission",
            |w, _| w.prepare(true, [Reply::Conflict]),
        )
        .given(
            "the runner can return a receipt with a different request identity",
            |w, _| w.prepare(true, [Reply::WrongIdentity]),
        )
        .when(
            "the caller requests the planning task through MCP",
            |w, _| w.submit(),
        )
        .when(
            "the caller requests discovery and directly invokes the submission tool",
            |w, _| {
                w.rpc("tools/list", json!({}))?;
                w.submit()
            },
        )
        .when(
            "the caller retries the same request after the transport error",
            |w, _| {
                w.submit()?;
                w.submit()
            },
        )
        .then(
            "MCP returns the queued task UUID and initial event sequence",
            |w, _| {
                w.assert_dispatches(1)?;
                ensure(is_queued(&w.replies[0]), "missing matching queued receipt")
            },
        )
        .then(
            "the tool is hidden and the direct request is rejected before runner I/O",
            |w, _| {
                w.assert_dispatches(0)?;
                let tools = w.replies[0]["tools"]
                    .as_array()
                    .ok_or("expected tool list")?;
                ensure(
                    tools.iter().any(|tool| tool["name"] == "get_task")
                        && tools.iter().all(|tool| tool["name"] != WORK_SUBMIT_TOOL)
                        && is_error(&w.replies[1], "task submission is not granted"),
                    "submission grant did not constrain discovery and invocation",
                )
            },
        )
        .then(
            "the caller sees an uncertain result followed by the queued task UUID",
            |w, _| {
                w.assert_dispatches(2)?;
                ensure(
                    is_error(&w.replies[0], UNCERTAIN) && is_queued(&w.replies[1]),
                    "wrong retry outcomes",
                )
            },
        )
        .then(
            "both requests use the same subject-scoped idempotency key",
            |w, _| {
                let script = w.runner.0.lock().unwrap();
                let first = &script.1[0];
                let second = &script.1[1];
                let key_material =
                    json!(["mcp-work-submit-v1", SUBJECT, "fixture-submission"]).to_string();
                let expected = forge_mcp::db::util::sha256_hex(key_material.as_bytes());
                ensure(
                    first["idempotency_key"] == expected
                        && second["idempotency_key"] == expected
                        && first["request_id"] != second["request_id"],
                    "retry lost subject-scoped idempotency or reused the correlation ID",
                )
            },
        )
        .then(
            "MCP reports the conflict without returning a queued receipt",
            |w, _| {
                w.assert_dispatches(1)?;
                ensure(
                    is_error(
                        &w.replies[0],
                        "submission conflicts with this key, base revision or workflow policy",
                    ),
                    "expected the runner conflict",
                )
            },
        )
        .then(
            "MCP reports uncertainty and asks the caller to reuse its original key",
            |w, _| {
                w.assert_dispatches(1)?;
                ensure(
                    is_error(&w.replies[0], UNCERTAIN),
                    "MCP accepted an unrelated receipt",
                )
            },
        );
    assert_eq!(
        verify(FEATURE, &steps)
            .unwrap_or_else(|error| panic!("{error}"))
            .scenarios,
        5
    );
}
