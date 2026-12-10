use std::io::Write;
use std::net::TcpListener;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use forge_host::runner_http::Services;
use forge_mcp::db::app::McpApp;
use forge_mcp::db::auth::{generate_token, salted_token_hash};
use forge_mcp::db::config::load_config;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::runner_composition::create_work_service;
use forge_postgres::PgConfig;
use serde_json::json;

struct Runner {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.thread.take().unwrap().join().unwrap();
    }
}

#[test]
fn authenticated_mcp_submission_commits_one_task_and_one_queued_event() {
    if !pg16_available() {
        return;
    }
    let mut fixture = Harness::new(true);
    let app = &fixture.app;
    let token = &fixture.token;
    let reader_token = &fixture.reader_token;
    let snapshot = &fixture.snapshot;
    let cluster = &fixture.cluster;
    let authenticate = |token: &str| {
        app.auth
            .authenticate(&[("Authorization".into(), format!("Bearer {token}"))])
            .unwrap()
    };
    let submitter = authenticate(token);
    let reader = authenticate(reader_token);
    let tools = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let tool_names = |who| {
        app.handle_rpc(&tools, who).unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert!(tool_names(&submitter).contains(&"forge.work_submit".to_owned()));
    assert!(!tool_names(&reader).contains(&"forge.work_submit".to_owned()));

    let mut call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"forge.work_submit","arguments":{
        "project_alias":"homelab", "agent_profile":"grok-primary",
        "base_revision":"a".repeat(40), "workflow_policy_digest":snapshot["policy_digest"],
        "prompt":"Create a plan", "acceptance_criteria":"Return a plan",
        "idempotency_key":"mcp-fixture-retry", "view":"structured"
    }}});
    assert_eq!(
        app.handle_rpc(&call, &reader).unwrap()["result"]["isError"],
        true
    );
    call["params"]["arguments"]["agent_profile"] = json!("codex-primary");
    assert_eq!(
        app.handle_rpc(&call, &submitter).unwrap()["result"]["isError"],
        true
    );
    call["params"]["arguments"]["agent_profile"] = json!("grok-primary");
    let first = app.handle_rpc(&call, &submitter).unwrap();
    assert_eq!(first["result"]["isError"], false, "{first}");
    let first = &first["result"]["structuredContent"];
    let second = app.handle_rpc(&call, &submitter).unwrap();
    assert_eq!(first, &second["result"]["structuredContent"]);
    assert_eq!(first["event"], "queued");
    assert_eq!(first["sequence"], 1);

    call["params"]["arguments"]["prompt"] = json!("Different plan with the same key");
    let conflict = app.handle_rpc(&call, &submitter).unwrap();
    assert_eq!(conflict["result"]["isError"], true);

    let cancel = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forge.work_cancel","arguments":{
        "project_alias":"homelab","task_id":first["task_id"],"expected_revision":1,"idempotency_key":"cancel-once","view":"structured"
    }}});
    assert_eq!(
        app.handle_rpc(&cancel, &reader).unwrap()["result"]["isError"],
        true
    );
    let uncertain = app.handle_rpc(&cancel, &submitter).unwrap();
    assert_eq!(uncertain["result"]["isError"], true, "{uncertain}");
    let replay = app.handle_rpc(&cancel, &submitter).unwrap();
    assert_eq!(replay["result"]["isError"], false, "{replay}");
    assert_eq!(
        replay["result"]["structuredContent"]["task_id"],
        first["task_id"]
    );
    assert_eq!(replay["result"]["structuredContent"]["status"], "cancelled");
    fixture.lost_reply.take().unwrap().join().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let db = cluster.connect("postgres").await.unwrap();
        let rows = db
            .query(
                "SELECT t.id::text, e.event_kind, e.sequence FROM forge_agent.coding_tasks t
             JOIN forge_agent.coding_events e ON t.id = e.task_id WHERE t.owner_id = 'mcp-fixture' ORDER BY e.sequence",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].get::<_, String>(0), first["task_id"]);
        assert_eq!(rows[1].get::<_, String>(1), "cancelled");
        assert_eq!(rows[0].get::<_, String>(0), first["task_id"]);
        assert_eq!(rows[0].get::<_, String>(1), "queued");
        assert_eq!(rows[0].get::<_, i64>(2), 1);
    });
}

#[path = "support/lost_response.rs"]
mod lost_response;

#[path = "support/mcp_runner_fixture.rs"]
mod fixture;
use fixture::Harness;

#[path = "support/mcp_readonly_control_sagas.rs"]
mod readonly_control_sagas;

#[path = "support/mcp_branch_controls.rs"]
mod branch_controls;

#[path = "support/runner_review_decision.rs"]
mod runner_review_decision;

#[path = "support/mcp_drive_packet.rs"]
mod mcp_drive_packet;
