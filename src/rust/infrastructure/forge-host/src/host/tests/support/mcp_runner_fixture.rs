//! Compose real MCP and runner services against an isolated PostgreSQL 16 instance.
use super::*;

pub(super) struct Harness {
    // Drop the worker before releasing its database and private socket.
    _runner: Runner,
    pub(super) cluster: DisposablePostgresCluster,
    pub(super) app: Arc<McpApp>,
    pub(super) token: String,
    pub(super) reader_token: String,
    pub(super) snapshot: serde_json::Value,
    pub(super) lost_reply: Option<std::thread::JoinHandle<()>>,
}

impl Harness {
    pub(super) fn new(drop_first_control: bool) -> Self {
        let cluster = DisposablePostgresCluster::start().unwrap();
        let work = work_config();
        cluster
            .enroll_kernel_principals(&work.owner, "homelab")
            .unwrap();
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
        let drive_svc =
            forge_postgres::runner_composition::create_drive_packet_service(&work, &pg).unwrap();
        let drive_packets = Arc::new(drive_svc);

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime
            .block_on(cluster.admin_exec(
                &[
                    "CREATE ROLE homelab_mcp LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION CONNECTION LIMIT 8",
                    "GRANT CONNECT ON DATABASE forge_agent TO homelab_mcp",
                    "ALTER ROLE homelab_mcp SET default_transaction_read_only=on",
                    "CREATE SCHEMA observed",
                    "CREATE TABLE observed.items (id integer PRIMARY KEY, private_value text)",
                    "CREATE SEQUENCE observed.forbidden_seq",
                    "INSERT INTO observed.items VALUES (1, 'one'), (2, 'two')",
                    "GRANT USAGE ON SCHEMA observed TO homelab_mcp",
                    "GRANT SELECT(id) ON observed.items TO homelab_mcp",
                    "CREATE SCHEMA hidden_observed",
                    "CREATE TABLE hidden_observed.notes (never_visible text)",
                    "GRANT SELECT ON hidden_observed.notes TO homelab_mcp",
                ],
                false,
            ))
            .unwrap();
        let grant = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../src/resources/deploy/mission-control/mcp-postgres/sql/grant-mcp-readonly.sql");
        let (code, _out, error) = cluster.run_sql_script(&grant, "postgres").unwrap();
        assert_eq!(code, 0, "protected read-grant verification: {error}");
        let Connected {
            runner,
            app,
            token,
            reader_token,
            lost_reply,
            ..
        } = connect(
            &cluster.root,
            pg,
            service,
            drive_packets,
            drop_first_control.then_some(2),
        );
        Self {
            _runner: runner,
            cluster,
            app,
            token,
            reader_token,
            snapshot,
            lost_reply,
        }
    }
}

pub(super) fn work_config() -> forge_work::work_config::WorkApiConfig {
    forge_work::work_config::parse_work_config(&json!({
        "owner":"mcp-fixture","allowed_projects":["homelab"],"allowed_modes":["plan","review","implement"],
        "profiles": {
            "grok-primary":{"backend":"grok","model":"fixture","resource_profile":"forge-coding-v10","branch":"feature/grok","execution_enabled":true},
            "codex-primary":{"backend":"codex","model":"gpt-5","resource_profile":"forge-coding-v10"}
        },
        "project_workflows":{"homelab":{"author_profile":"grok-primary","reviewer_profile":"codex-primary"}},
        "workflow_policy_compatibility":"forge-frozen-workflow-roles-v1"
    }))
    .unwrap()
}

pub(super) struct Connected {
    pub(super) other_reviewer_token: String,
    pub(super) subject: String,
    pub(super) runner: Runner,
    pub(super) app: Arc<McpApp>,
    pub(super) token: String,
    pub(super) reader_token: String,
    pub(super) lost_reply: Option<std::thread::JoinHandle<()>>,
}

pub(super) fn connect(
    root: &std::path::Path,
    pg: PgConfig,
    service: Arc<forge_work::work_api::WorkApiService>,
    drive_packets: Arc<dyn forge_work::drive_packet::DrivePacketDispatchPort>,
    lose_first_of: Option<usize>,
) -> Connected {
    let services = Arc::new(Services {
        workspace: pg,
        work: Some(service),
        usage: None,
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: None,
        defect_dlq: None,
        rc_smoke: None,
        drive_packets: Some(drive_packets),
    });
    let token_hex = "a".repeat(64);
    let credential = root.join("mcp-submit.token");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&credential)
        .unwrap()
        .write_all(token_hex.as_bytes())
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1/dispatch", listener.local_addr().unwrap());
    let control_token = "3".repeat(64);
    let control_file = root.join("mcp-control.token");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&control_file)
        .unwrap()
        .write_all(control_token.as_bytes())
        .unwrap();
    let drive_token = "4".repeat(64);
    let drive_file = root.join("mcp-drive.token");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&drive_file)
        .unwrap()
        .write_all(drive_token.as_bytes())
        .unwrap();
    let upstream = listener.local_addr().unwrap();
    let canonical_url = format!("http://{upstream}/forge/v1/dispatch");
    let (control_url, lost_reply) = if let Some(count) = lose_first_of {
        let (url, join) = lost_response::forward_control(upstream, count);
        (url, Some(join))
    } else {
        (canonical_url.clone(), None)
    };
    let stop = Arc::new(AtomicBool::new(false));
    let shutdown = stop.clone();
    let restricted = token_hex.clone();
    let runner = Runner {
        stop,
        thread: Some(std::thread::spawn(move || {
            forge_host::runner_http::serve_with_scoped_credentials(
                listener,
                services,
                Arc::new("b".repeat(64)),
                Some(Arc::new(restricted)),
                Some(Arc::new(control_token)),
                Some(Arc::new(drive_token)),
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
    let (other_id, other_reviewer_token) = generate_token();
    let store = root.join("mcp-tokens.json");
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
            json!({"version":1,"tokens":[record(&id,&token),record(&reader_id,&reader_token),record(&other_id,&other_reviewer_token)]})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let config = root.join("mcp-server.json");
    std::fs::write(
        &config,
        json!({
            "allowed_hosts":["mcp.fixture"],"token_file":store,
            "dsn":format!("host={} dbname=forge_agent user=homelab_mcp",root.display()),
            "statement_timeout_ms":1000,
            "task_control": {
                "dispatch_url": control_url,
                "credential_file": control_file,
                "grants": [
                    {
                        "subject": format!("static:{id}"),
                        "project_alias": "homelab",
                        "operation": "cancel"
                    },
                    {
                        "subject": format!("static:{id}"),
                        "project_alias": "homelab",
                        "operation": "decide",
                        "agent_profile": "grok-primary"
                    },
                    {
                        "subject": format!("static:{other_id}"),
                        "project_alias": "homelab",
                        "operation": "decide",
                        "agent_profile": "grok-primary"
                    }
                ]
            },
            "task_submit": {
                "dispatch_url": endpoint,
                "credential_file": credential,
                "grants": [{
                    "subject": format!("static:{id}"),
                    "project_alias": "homelab",
                    "agent_profile": "grok-primary"
                }]
            },
            "drive_packet_notify": {
                "dispatch_url": canonical_url,
                "credential_file": drive_file,
                "grants": [{
                    "subject": format!("static:{id}"),
                    "project_alias": "homelab",
                    "allowed_kinds": ["plan", "candidate_test"]
                }]
            }
        })
        .to_string(),
    )
    .unwrap();
    let app = forge_mcp::db::boot::assemble_gateway(
        Arc::new(load_config(config.to_str().unwrap()).unwrap()),
        true,
        None,
        |message| panic!("protected MCP gateway warning: {message}"),
    )
    .unwrap();
    Connected {
        other_reviewer_token,
        subject: format!("static:{id}"),
        runner,
        app,
        token,
        reader_token,
        lost_reply,
    }
}

pub(super) fn call(
    app: &Arc<McpApp>,
    token: &str,
    name: &str,
    mut args: serde_json::Value,
) -> serde_json::Value {
    use forge_mcp::db::http::test_support::wire::{request, transact};
    args["view"] = json!("structured");
    let msg = json!({"jsonrpc":"2.0","id":27,"method":"tools/call","params":{"name":name,"arguments":args}});
    let headers = [
        ("Host", "mcp.fixture"),
        ("Authorization", &format!("Bearer {token}")),
        ("Content-Type", "application/json"),
    ];
    let reply = transact(
        app.clone(),
        &[request("POST", "/mcp", &headers, &msg.to_string())],
    )
    .remove(0);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["id"], 27);
    reply.body["result"].clone()
}
