use std::io::Write;
use std::net::TcpListener;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use forge_host::runner_http::{serve_with_credentials, Services};
use forge_mcp_db::app::McpApp;
use forge_mcp_db::auth::{generate_token, salted_token_hash, BearerTokenAuth, FailureLimiter};
use forge_mcp_db::backend::Backend;
use forge_mcp_db::config::load_config;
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
    let cluster = DisposablePostgresCluster::start().unwrap();
    let work = forge_work::work_config::parse_work_config(&json!({
        "owner":"mcp-fixture","allowed_projects":["homelab"],"allowed_modes":["plan","review","implement"],
        "profiles": {
            "grok-primary":{"backend":"grok","model":"fixture","resource_profile":"forge-coding-v10","branch":"feature/grok","execution_enabled":true},
            "codex-primary":{"backend":"codex","model":"gpt-5","resource_profile":"forge-coding-v10"}
        },
        "project_workflows":{"homelab":{"author_profile":"grok-primary","reviewer_profile":"codex-primary"}},
        "workflow_policy_compatibility":"forge-frozen-workflow-roles-v1"
    })).unwrap();
    let snapshot = work
        .project_workflow("homelab")
        .unwrap()
        .snapshot(
            &work,
            &work.repair_policy,
            &forge_work::work_config::native_policy_matches,
        )
        .unwrap();
    let mut pg = PgConfig::new(&work.owner);
    pg.host = cluster.root.to_string_lossy().into_owned();
    pg.user = "forge_agent".into();
    let service = create_work_service(&work, &pg).unwrap().service;

    let token_hex = "a".repeat(64);
    let credential = cluster.root.join("mcp-submit.token");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&credential)
        .unwrap()
        .write_all(token_hex.as_bytes())
        .unwrap();
    let services = Arc::new(Services {
        workspace: pg,
        inference_model: None,
        work: Some(service),
        jenkins: None,
        usage: None,
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/dispatch", listener.local_addr().unwrap());
    let control_token = "3".repeat(64);
    let control_file = cluster.root.join("mcp-control.token");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&control_file)
        .unwrap()
        .write_all(control_token.as_bytes())
        .unwrap();
    let upstream = listener.local_addr().unwrap();
    let (control_url, lost_reply) = lost_response::forward_control(upstream);
    let stop = Arc::new(AtomicBool::new(false));
    let shutdown = stop.clone();
    let restricted = token_hex.clone();
    let _runner = Runner {
        stop,
        thread: Some(std::thread::spawn(move || {
            serve_with_credentials(
                listener,
                services,
                Arc::new("b".repeat(64)),
                Some(Arc::new(restricted)),
                Some(Arc::new(control_token)),
                Arc::new(AtomicBool::new(true)),
                shutdown,
            )
        })),
    };

    let client: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(std::time::Duration::from_secs(5)))
        .build()
        .into();
    let denied = client
        .post(&endpoint)
        .header("Authorization", format!("Bearer {token_hex}"))
        .header("Content-Type", "application/json")
        .header("Forge-Envelope-Version", "1")
        .header("Forge-Contract-Version", "1")
        .header("Forge-Request-Id", "fixture-denied")
        .header("Forge-Destination", "ide.work.cancel")
        .send("{}")
        .unwrap();
    assert_eq!(denied.status().as_u16(), 403);

    let (id, token) = generate_token();
    let (reader_id, reader_token) = generate_token();
    let store = cluster.root.join("mcp-tokens.json");
    let record = |id: &str, token: &str| {
        let salt = "c".repeat(32);
        json!({"id":id,"name":"fixture","salt":salt,"sha256":salted_token_hash(&salt, token),
            "scopes":["read"],"created_at":"2025-01-01T00:00:00Z","expires_at":"2099-01-01T00:00:00Z","revoked_at":null})
    };
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&store)
        .unwrap()
        .write_all(
            json!({"version":1,"tokens":[record(&id,&token),record(&reader_id,&reader_token)]})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let config = cluster.root.join("mcp-server.json");
    std::fs::write(&config, json!({
        "token_file":store,
        "task_control":{"dispatch_url":control_url, "credential_file":control_file,
            "grants":[{"subject":format!("static:{id}"),"project_alias":"homelab","operation":"cancel"}]},
        "task_submit":{
            "dispatch_url":endpoint, "credential_file":credential,
            "grants":[{"subject":format!("static:{id}"),"project_alias":"homelab","agent_profile":"grok-primary"}]
        }
    }).to_string()).unwrap();
    let app = McpApp::new(
        Arc::new(load_config(config.to_str().unwrap()).unwrap()),
        Arc::new(BearerTokenAuth::new(&store)),
        Backend::new("unavailable-in-this-fixture".into(), 100),
        Arc::new(FailureLimiter::new(5, 60, 60, 60)),
    );
    let authenticate = |token: &str| {
        app.auth
            .authenticate(&[("Authorization".into(), format!("Bearer {token}"))])
            .unwrap()
    };
    let submitter = authenticate(&token);
    let reader = authenticate(&reader_token);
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
    lost_reply.join().unwrap();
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
        assert_eq!(rows[1].get::<_,String>(0),first["task_id"]);
        assert_eq!(rows[1].get::<_,String>(1),"cancelled");
        assert_eq!(rows[0].get::<_, String>(0), first["task_id"]);
        assert_eq!(rows[0].get::<_, String>(1), "queued");
        assert_eq!(rows[0].get::<_, i64>(2), 1);
    });
}

#[path = "support/lost_response.rs"]
mod lost_response;
