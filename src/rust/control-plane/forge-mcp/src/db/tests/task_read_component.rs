use forge_core::{bootstrap::Registry, io_client::IoClient};
use forge_mcp::db::{
    app::McpApp,
    backend::{Cell, QueryOutcome, ToolError},
    task_read::{TaskRead, TaskReaderFactory, TaskSection},
};
mod support;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct MemoryTasks {
    calls: Mutex<Vec<TaskRead>>,
}
impl IoClient for MemoryTasks {
    type Request = TaskRead;
    type Response = QueryOutcome;
    type Error = ToolError;
    fn execute(&self, request: TaskRead) -> Result<QueryOutcome, ToolError> {
        self.calls.lock().unwrap().push(request);
        if request.id != uuid::Uuid::parse_str(ID).unwrap() {
            return Ok(QueryOutcome {
                columns: vec![],
                rows: vec![],
                has_more: false,
            });
        }
        let (columns, values) = match request.section {
            TaskSection::Brief => (
                vec!["title", "status", "mode", "agent_profile"],
                vec![
                    Cell::Text("Fix the leak".into()),
                    Cell::Text("queued".into()),
                    Cell::Text("plan".into()),
                    Cell::Text("codex-author".into()),
                ],
            ),
            TaskSection::Assignment => (
                vec!["prompt", "acceptance_criteria"],
                vec![
                    Cell::Text("Private assignment".into()),
                    Cell::Text("Keep history".into()),
                ],
            ),
            TaskSection::Metadata => (
                vec![
                    "project_alias",
                    "base_revision",
                    "workflow_id",
                    "task_kind",
                    "revision",
                ],
                vec![
                    Cell::Text("homelab".into()),
                    Cell::Text("a".repeat(40)),
                    Cell::Null,
                    Cell::Text("feature".into()),
                    Cell::Int(7),
                ],
            ),
        };
        Ok(QueryOutcome {
            columns: columns.into_iter().map(str::to_owned).collect(),
            rows: vec![values],
            has_more: false,
        })
    }
}
const ID: &str = "ef9990ba-a143-4807-9fa3-c8c0302bc601";
fn app(memory: Arc<MemoryTasks>) -> McpApp {
    assert!(memory.calls.lock().unwrap().is_empty());
    let app = support::app(memory.clone());
    assert!(memory.calls.lock().unwrap().is_empty());
    app
}
fn call(app: &McpApp, arguments: Value, read: bool) -> Value {
    support::call(app, arguments, &support::principal(read), 9)
}

#[test]
fn rpc_admission_preserves_ids_and_discovers_only_configured_tools() {
    let memory = Arc::new(MemoryTasks::default());
    let app = app(memory.clone());
    let principal = support::principal(true);
    let cases = [
        (json!([]), json!(null), -32600),
        (
            json!({"jsonrpc":"1.0","id":"wrong-version","method":"ping"}),
            json!("wrong-version"),
            -32600,
        ),
        (
            json!({"jsonrpc":"2.0","id":17,"method":"ping","params":[1]}),
            json!(17),
            -32602,
        ),
        (
            json!({"jsonrpc":"2.0","id":18,"method":"unknown"}),
            json!(18),
            -32601,
        ),
    ];
    for (request, id, code) in cases {
        let response = app.handle_rpc(&request, &principal).unwrap();
        assert_eq!(response["id"], id);
        assert_eq!(response["error"]["code"], code);
    }
    assert!(app
        .handle_rpc(
            &json!({"jsonrpc":"2.0","method":"ping","params":[1]}),
            &principal
        )
        .is_none());
    let response = app
        .handle_rpc(
            &json!({"jsonrpc":"2.0","id":19,"method":"initialize","params":{"protocolVersion":"future"}}),
            &principal,
        )
        .unwrap();
    assert_eq!(
        response["result"]["protocolVersion"],
        forge_mcp::db::app::PROTOCOL_VERSIONS[0]
    );
    assert_eq!(
        response["result"]["serverInfo"]["title"],
        "Homelab PostgreSQL (read-only)"
    );
    let response = app
        .handle_rpc(
            &json!({"jsonrpc":"2.0","id":20,"method":"tools/list"}),
            &principal,
        )
        .unwrap();
    let names: Vec<_> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["query", "list_tables", "describe_table", "get_task"]
    );
    assert!(memory.calls.lock().unwrap().is_empty());
}

#[test]
fn query_shape_and_cursor_errors_return_before_any_database_attempt() {
    let memory = Arc::new(MemoryTasks::default());
    let app = app(memory.clone());
    let principal = support::principal(true);
    for (name, arguments, detail) in [
        ("query", json!("SELECT 1"), "arguments must be an object"),
        (
            "query",
            json!({"sql":"SELECT 1","unexpected":true}),
            "unexpected arguments (use sql, page_size, cursor)",
        ),
        (
            "query",
            json!({"sql":"SELECT 1","page_size":1.5}),
            "page_size must be a positive integer",
        ),
        (
            "query",
            json!({"sql":"SELECT 1","cursor":9}),
            "invalid cursor",
        ),
        (
            "list_tables",
            json!({"schema":false}),
            "arguments are schema (string), page_size and cursor",
        ),
        (
            "list_tables",
            json!({"schema":"public","cursor":"malformed"}),
            "invalid cursor",
        ),
        (
            "describe_table",
            json!({"schema":"public","table":null}),
            "schema and table must be strings",
        ),
    ] {
        let result = app.call_tool(&json!({"name":name,"arguments":arguments}), &principal);
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["text"], detail);
    }
    assert!(memory.calls.lock().unwrap().is_empty());
}

#[test]
fn cell_conversion_preserves_typed_and_unicode_values_with_a_character_cap() {
    use forge_mcp::db::app::json_value;

    assert_eq!(
        json_value(
            &Cell::Array(vec![
                Cell::Bool(true),
                Cell::Float(f64::NAN),
                Cell::Float(f64::INFINITY),
                Cell::Float(f64::NEG_INFINITY),
                Cell::Float(1.25),
                Cell::Text("é界🧪abc".into()),
                Cell::Bytes(vec![0x00, 0x11, 0xfe]),
                Cell::Json(json!({"nested":["é界🧪abc",true],"n":7})),
            ]),
            4,
        ),
        json!([
            true, "nan", "inf", "-inf", 1.25, "é界🧪a…", "\\x0011…",
            {"nested":["é界🧪a…",true],"n":7}
        ])
    );
}

#[test]
fn normal_dispatch_selects_in_memory_port_and_preserves_all_public_views() {
    let memory = Arc::new(MemoryTasks::default());
    let app = app(memory.clone());
    let brief = call(&app, json!({"id":ID}), true);
    assert_eq!(brief["id"], 9);
    assert_eq!(
        brief["result"]["content"][0]["text"],
        json!({"agent_profile":"codex-author", "mode":"plan", "status":"queued", "title":"Fix the leak"}).to_string()
    );
    assert!(brief["result"].get("structuredContent").is_none());
    let assignment = call(
        &app,
        json!({"id":ID,"section":"assignment","view":"structured"}),
        true,
    );
    assert_eq!(
        assignment["result"]["structuredContent"],
        json!({"prompt":"Private assignment","acceptance_criteria":"Keep history"})
    );
    assert_eq!(assignment["result"]["content"], json!([]));
    let metadata = call(
        &app,
        json!({"id":ID,"section":"metadata","view":"full"}),
        true,
    );
    assert_eq!(metadata["result"]["structuredContent"]["revision"], 7);
    assert_eq!(
        metadata["result"]["structuredContent"]["workflow_id"],
        Value::Null
    );
    let calls = memory.calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls.iter().map(|r| r.section).collect::<Vec<_>>(),
        vec![
            TaskSection::Brief,
            TaskSection::Assignment,
            TaskSection::Metadata
        ]
    );
    assert!(calls.iter().all(|r| r.id.to_string() == ID));
}
#[test]
fn invalid_requests_and_missing_scope_have_zero_effects() {
    let memory = Arc::new(MemoryTasks::default());
    let app = app(memory.clone());
    for args in [
        json!({"id":"bad"}),
        json!({"id":ID,"section":"arbitrary"}),
        json!({"id":ID,"section":[]}),
        json!({"id":ID,"sql":"DELETE"}),
        json!({"id":ID,"view":"bad"}),
        json!([1]),
    ] {
        assert_eq!(call(&app, args, true)["result"]["isError"], true);
    }
    assert_eq!(
        call(&app, json!({"id":ID}), false)["result"]["isError"],
        true
    );
    assert!(memory.calls.lock().unwrap().is_empty());
}
#[test]
fn missing_task_is_an_honest_single_read_failure() {
    let memory = Arc::new(MemoryTasks::default());
    let app = app(memory.clone());
    let response = call(&app, json!({"id":uuid::Uuid::nil().to_string()}), true);
    assert_eq!(response["result"]["content"][0]["text"], "task not found");
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(memory.calls.lock().unwrap().len(), 1);
}
#[test]
fn duplicate_task_read_binding_is_rejected_before_creation() {
    let memory = Arc::new(MemoryTasks::default());
    let first = TaskReaderFactory::new(memory.clone()).register().unwrap();
    let second = TaskReaderFactory::new(memory.clone()).register().unwrap();
    assert!(Registry::new()
        .register(first)
        .unwrap()
        .register(second)
        .is_err());
    assert!(memory.calls.lock().unwrap().is_empty());
}

#[test]
fn selected_client_failure_is_reported_without_a_fallback_read() {
    struct Unavailable(Mutex<usize>);
    impl IoClient for Unavailable {
        type Request = TaskRead;
        type Response = QueryOutcome;
        type Error = ToolError;
        fn execute(&self, _: TaskRead) -> Result<QueryOutcome, ToolError> {
            *self.0.lock().unwrap() += 1;
            Err(ToolError("database is unavailable".into()))
        }
    }
    let client = Arc::new(Unavailable(Mutex::new(0)));
    let app = support::app(client.clone());
    let response = call(&app, json!({"id":ID}), true);
    assert_eq!(response["result"]["isError"], true);
    assert_eq!(
        response["result"]["content"][0]["text"],
        "database is unavailable"
    );
    assert_eq!(*client.0.lock().unwrap(), 1);
}
