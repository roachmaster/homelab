//! Real MCP JSON-RPC dispatch over a typed, host-selected in-memory task source.
//! No PostgreSQL connection, filesystem credential, network or model is used.
use forge_core::io_client::IoClient;
use forge_mcp::db::{
    app::McpApp,
    auth::Principal,
    backend::{Cell, QueryOutcome, ToolError},
    task_read::{TaskRead, TaskSection},
};
#[path = "../../../control-plane/forge-mcp/src/db/tests/support/mod.rs"]
mod support;
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
const ID: &str = "ef9990ba-a143-4807-9fa3-c8c0302bc601";
struct MemoryTasks {
    empty: bool,
    reads: Mutex<Vec<TaskRead>>,
}
impl IoClient for MemoryTasks {
    type Request = TaskRead;
    type Response = QueryOutcome;
    type Error = ToolError;
    fn execute(&self, request: TaskRead) -> Result<QueryOutcome, ToolError> {
        self.reads.lock().unwrap().push(request);
        let (columns, values) = match request.section {
            TaskSection::Brief => (
                vec!["title", "status", "mode", "agent_profile"],
                vec!["Repair the drain", "queued", "plan", "codex-author"],
            ),
            TaskSection::Assignment => (
                vec!["prompt", "acceptance_criteria"],
                vec!["Preserve existing evidence", "Stop the leak"],
            ),
            TaskSection::Metadata => (vec!["project_alias"], vec!["homelab"]),
        };
        Ok(QueryOutcome {
            columns: columns.into_iter().map(str::to_owned).collect(),
            rows: if self.empty {
                vec![]
            } else {
                vec![values.into_iter().map(|s| Cell::Text(s.into())).collect()]
            },
            has_more: false,
        })
    }
}
#[derive(Default)]
struct World {
    app: Option<McpApp>,
    source: Option<Arc<MemoryTasks>>,
    reader: Option<Principal>,
    response: Option<Value>,
}
fn setup(w: &mut World, empty: bool, read: bool) -> Result<(), String> {
    let source = Arc::new(MemoryTasks {
        empty,
        reads: Mutex::new(vec![]),
    });
    w.app = Some(support::app(source.clone()));
    ensure(
        source.reads.lock().unwrap().is_empty(),
        "creating selected reader must have zero effects",
    )?;
    w.source = Some(source);
    w.reader = Some(support::principal(read));
    Ok(())
}
fn request(w: &mut World, args: Value) -> Result<(), String> {
    w.response = Some(support::call(
        w.app.as_ref().unwrap(),
        args,
        w.reader.as_ref().unwrap(),
        3,
    ));
    ensure(
        w.response.is_some(),
        "request must return a JSON-RPC response",
    )
}
fn reads(w: &World) -> usize {
    w.source.as_ref().unwrap().reads.lock().unwrap().len()
}
fn payload(w: &World) -> Result<Value, String> {
    let response = w.response.as_ref().unwrap();
    ensure(response["id"] == 3, "response correlation is preserved")?;
    ensure(
        response["result"]["isError"] == false,
        "successful task response expected",
    )?;
    ensure(
        response["result"].get("structuredContent").is_none(),
        "default view is compact text only",
    )?;
    serde_json::from_str(
        response["result"]["content"][0]["text"]
            .as_str()
            .ok_or("missing compact text")?,
    )
    .map_err(|e| e.to_string())
}
fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "a connected agent can read tasks from the selected task source",
            |w, _| setup(w, false, true),
        )
        .given(
            "a connected agent may request a task without read scope",
            |w, _| setup(w, false, false),
        )
        .given(
            "a connected agent can read tasks from an empty task source",
            |w, _| setup(w, true, true),
        )
        .when("the agent requests a task without a section", |w, _| {
            request(w, json!({"id":ID}))
        })
        .when("the agent requests the assignment section", |w, _| {
            request(w, json!({"id":ID,"section":"assignment"}))
        })
        .when("the agent requests an invalid task identifier", |w, _| {
            request(w, json!({"id":"invalid"}))
        })
        .then(
            "the response contains the brief and excludes the assignment",
            |w, _| {
                let value = payload(w)?;
                let expected = json!({
                    "title": "Repair the drain",
                    "status": "queued",
                    "mode": "plan",
                    "agent_profile": "codex-author"
                });
                ensure(
                    value == expected,
                    "exact brief, no prompt or acceptance data",
                )?;
                ensure(reads(w) == 1, "one selected source read")
            },
        )
        .then(
            "the response contains the task instructions without unrelated fields",
            |w, _| {
                let expected = json!({
                    "prompt": "Preserve existing evidence",
                    "acceptance_criteria": "Stop the leak"
                });
                ensure(payload(w)? == expected, "exact assignment projection")?;
                ensure(reads(w) == 1, "one selected source read")
            },
        )
        .then(
            "the response reports refusal and no task read occurs",
            |w, _| {
                ensure(
                    w.response.as_ref().unwrap()["result"]["isError"] == true,
                    "request refused",
                )?;
                ensure(
                    reads(w) == 0,
                    "invalid or unauthorized request must have zero effects",
                )
            },
        )
        .then(
            "the response reports a missing task after one read",
            |w, _| {
                let result = &w.response.as_ref().unwrap()["result"];
                ensure(
                    result["isError"] == true && result["content"][0]["text"] == "task not found",
                    "absence is explicit",
                )?;
                ensure(reads(w) == 1, "one read without invented fallback")
            },
        )
}
#[test]
fn mcp_db_task_reads_feature() {
    let report = verify(
        include_str!("../features/mcp_db_task_reads.feature"),
        &steps(),
    )
    .unwrap();
    assert_eq!(report.scenarios, 5);
}
