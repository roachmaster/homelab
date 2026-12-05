//! Drive the authenticated gateway over loopback with actual private credentials
//! and SQLite. Only the PostgreSQL and runner boundaries are replaced.
#![cfg(target_os = "linux")]
use forge_mcp_db as mcp;
use mcp::{
    app::{McpApp, MCP_PATH},
    auth::FailureLimiter,
    backend::Backend,
    config::load_config,
    http::handle_connection,
    oauth::DualAuth,
    util::sha256_hex,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};
#[path = "../../forge-mcp-db/tests/support/http_wire.rs"]
mod http_wire;
use http_wire::{request, transact, Reply};
#[path = "../../forge-mcp-db/tests/support/oauth_http.rs"]
mod oauth_http;
use oauth_http::*;
const HOST: &str = "mcp.fixture";
const ORIGIN: &str = "https://portal.fixture";
use forge_core::io_client::IoClient;
use forge_scene::bdd::{ensure, verify, Steps};
use mcp::auth::{generate_token, token_hash};
use mcp::backend::{QueryOutcome, SqlQueryRequest, ToolError};
use mcp::presence::{budget_fixture::inspect_budget, create_with_clock};
use mcp::util::iso_from_epoch;
use std::os::unix::fs::{symlink, MetadataExt};
use std::sync::{atomic::AtomicI64, Barrier, Mutex};

const READER: &str = "presence-reader-fixture-token-0000001";
const TASK: &str = "00000000-0000-4000-8000-000000000001";
const SECOND: &str = "00000000-0000-4000-8000-000000000002";

#[derive(Default)]
struct Query(AtomicUsize);
impl IoClient for Query {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;
    fn execute(&self, _: SqlQueryRequest) -> Result<QueryOutcome, ToolError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(ToolError("unexpected database call".into()))
    }
}

#[derive(Default)]
struct Runner(Mutex<BTreeMap<String, String>>);
impl IoClient for Runner {
    type Request = mcp::SubmitRequest;
    type Response = mcp::SubmitResponse;
    type Error = mcp::SubmitTransportError;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        assert_eq!(request.destination, "ide.work.cancel");
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["request_id"], request.request_id);
        assert_eq!(body["project_alias"], "homelab");
        let task = body["task_id"].as_str().unwrap();
        assert!(self
            .0
            .lock()
            .unwrap()
            .insert(
                task.into(),
                body["idempotency_key"].as_str().unwrap().into()
            )
            .is_none());
        Ok(mcp::SubmitResponse {status:200,body:serde_json::to_vec(&json!({"protocol_version":1,"event":{
            "kind":"work_cancel_recorded","request_id":request.request_id,"project_alias":"homelab","task_id":task,
            "base_revision":1,"revision":2,"status":"cancelled"}})).unwrap()})
    }
}

struct World {
    fixture: OAuthFixture,
    static_id: String,
    token: String,
    now: Arc<AtomicI64>,
    clock_reads: Arc<AtomicUsize>,
    sql: Arc<Query>,
    runner: Arc<Runner>,
    replies: Vec<Reply>,
    budget: Option<(u32, bool, bool)>,
    link_refused: bool,
    observed_rows: usize,
}

impl Default for World {
    fn default() -> Self {
        let mut fixture = OAuthFixture::new(|dir| {
            let path = dir.join("minimal.json");
            write_private(&path, json!({}));
            let config = Arc::new(load_config(path.to_str().unwrap()).unwrap());
            Arc::new(McpApp::new(
                config,
                Arc::new(mcp::auth::BearerTokenAuth::new(dir.join("tokens.json"))),
                Backend::new("host=/unused".into(), 1),
                Arc::new(FailureLimiter::new(1, 60, 90, 120)),
            ))
        });
        let (static_id, token) = generate_token();
        let scope = format!("static:{static_id}");
        let oauth = format!("oauth:{CLIENT}");
        let now = Arc::new(AtomicI64::new(1000));
        let sql = Arc::new(Query::default());
        let runner = Arc::new(Runner::default());
        let token_path = fixture.path.join("tokens.json");
        let replacement = token_path.with_extension("new");
        write_private(
            &replacement,
            json!({"version":1,"tokens":[{
                "id":static_id,"name":"fixture-token","scopes":["read"],
                "created_at":iso_from_epoch(100),"expires_at":iso_from_epoch(2000000000),
                "revoked_at":null,"sha256":token_hash(&token)
            }]}),
        );
        std::fs::rename(replacement, &token_path).unwrap();
        let reader = fixture.path.join("reader");
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&reader)
            .unwrap();
        file.write_all(READER.as_bytes()).unwrap();
        let mut subjects = json!({});
        subjects[&scope] = json!({"agent_id":"agent-0","label":"Static"});
        subjects[&oauth] = json!({"agent_id":"agent-1","label":"OAuth"});
        for n in 2..16 {
            subjects[format!("static:{n:012x}")] =
                json!({"agent_id":format!("agent-{n}"),"label":format!("Agent {n}")});
        }
        let config = json!({"allowed_hosts":[HOST],"allowed_origins":[ORIGIN],"presence":{"enabled":true,
            "subjects":subjects,"reader_token_file":reader,"store_path":fixture.path.join("presence.db")},
            "task_control":{"dispatch_url":"http://127.0.0.1:9/forge/v1/dispatch","credential_file":"/unused/control",
            "grants":[{"subject":scope,"project_alias":"homelab","operation":"cancel"},
                      {"subject":oauth,"project_alias":"homelab","operation":"cancel"}]}});
        let path = fixture.path.join("mcp.json");
        write_private(&path, config);
        let config = Arc::new(load_config(path.to_str().unwrap()).unwrap());
        let clock = now.clone();
        let clock_reads = Arc::new(AtomicUsize::new(0));
        let reads = clock_reads.clone();
        let auth = Arc::new(DualAuth {
            static_auth: Arc::new(mcp::auth::BearerTokenAuth::with_clock(
                token_path,
                true,
                Box::new(|| 1000),
            )),
            oauth: fixture.app.oauth.clone(),
        });
        let mut app = McpApp::new(
            config.clone(),
            auth,
            mcp::boot::assemble_backend_with(sql.clone()).unwrap(),
            Arc::new(FailureLimiter::new(10, 60, 90, 120)),
        )
        .with_task_control_client(runner.clone());
        app.presence = create_with_clock(
            &config.presence,
            Box::new(move || {
                reads.fetch_add(1, Ordering::SeqCst);
                clock.load(Ordering::SeqCst) as f64
            }),
        )
        .unwrap()
        .map(Arc::new);
        app.oauth = fixture.app.oauth.clone();
        fixture.app = Arc::new(app);
        Self {
            fixture,
            static_id,
            token,
            now,
            clock_reads,
            sql,
            runner,
            replies: Vec::new(),
            budget: None,
            link_refused: false,
            observed_rows: 0,
        }
    }
}

fn rpc(app: Arc<McpApp>, token: &str, name: &str, arguments: Value) -> Reply {
    let body = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":name,"arguments":arguments}});
    transact(
        app,
        &[request(
            "POST",
            MCP_PATH,
            &[
                ("Host", HOST),
                ("Authorization", &format!("Bearer {token}")),
                ("Content-Type", "application/json"),
            ],
            &body.to_string(),
        )],
    )
    .remove(0)
}
fn cancel(id: &str) -> Value {
    json!({"project_alias":"homelab","task_id":id,"expected_revision":1,"idempotency_key":"shared-key","view":"structured"})
}
impl World {
    fn read(&self, extra: &[(&str, &str)]) -> Reply {
        let bearer = format!("Bearer {READER}");
        let mut headers = vec![("Host", "localhost"), ("Authorization", bearer.as_str())];
        headers.extend_from_slice(extra);
        transact(
            self.fixture.app.clone(),
            &[request("GET", mcp::app::PRESENCE_PATH, &headers, "")],
        )
        .remove(0)
    }
    fn exchange(&self, code: &str, verifier: &str) -> Reply {
        self.fixture.form(
            "/oauth/token",
            fields([
                ("grant_type", "authorization_code"),
                ("client_id", CLIENT),
                ("client_secret", SECRET),
                ("code", code),
                ("redirect_uri", CALLBACK),
                ("code_verifier", verifier),
            ]),
            None,
        )
    }
    fn no_egress(&self) -> bool {
        self.sql.0.load(Ordering::SeqCst) == 0 && self.runner.0.lock().unwrap().is_empty()
    }
    fn snapshot_state(&self, i: usize, expected: &str) -> bool {
        self.replies[i].status == 200
            && self.replies[i].body["agents"]
                .as_array()
                .is_some_and(|agents| {
                    agents
                        .iter()
                        .any(|r| r["agent_id"] == "agent-0" && r["state"] == expected)
                })
    }
}

fn private_file(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        std::fs::metadata(w.fixture.path.join("presence.db"))
            .unwrap()
            .mode()
            & 0o777
            == 0o600,
        "private SQLite mode",
    )
}

fn send_heartbeats(w: &mut World, _: &[String]) -> Result<(), String> {
    for moment in [1000, 1060, 1120] {
        w.now.store(moment, Ordering::SeqCst);
        w.replies.push(rpc(
            w.fixture.app.clone(),
            &w.token,
            "heartbeat",
            json!({"view":"full"}),
        ));
    }
    for moment in [1300, 1301] {
        w.now.store(moment, Ordering::SeqCst);
        w.replies.push(w.read(&[]));
    }
    Ok(())
}

fn check_freshness(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.replies[..3].iter().enumerate().all(|(i, r)| {
            let h = &r.body["result"]["structuredContent"];
            r.status == 200
                && h["agent_id"] == "agent-0"
                && h["last_seen_at"] == iso_from_epoch(1000 + i as i64 * 60)
                && h["heartbeat_interval_seconds"] == 60
                && h["freshness_seconds"] == 180
        }) && w.snapshot_state(3, "online")
            && w.snapshot_state(4, "stale"),
        "heartbeat timestamps and freshness window",
    )
}

fn check_effects(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.no_egress()
            && w.replies
                .iter()
                .all(|r| !r.body.to_string().contains("ready")),
        "unexpected readiness or egress",
    )
}

fn declared_agents(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.fixture.app.config.presence.subjects.len() == 16,
        "configured identities",
    )
}

fn fill_store(w: &mut World, _: &[String]) -> Result<(), String> {
    let store = &w.fixture.app.presence.as_ref().unwrap().store;
    for n in 0..16 {
        store
            .heartbeat(&format!("agent-{n}"), 1000)
            .map_err(|e| e.to_string())?;
    }
    ensure(
        store.heartbeat("agent-16", 1000).is_err(),
        "extra identity accepted",
    )?;
    w.observed_rows = store.last_seen().unwrap().len();
    let path = w.fixture.path.join("presence.db");
    w.budget = Some(inspect_budget(store, &path));
    let actual = path.with_extension("original");
    std::fs::rename(&path, &actual).unwrap();
    symlink(actual, path).unwrap();
    w.link_refused = store.heartbeat("agent-0", 1060).is_err();
    Ok(())
}

fn check_budget(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.observed_rows == 16 && matches!(w.budget, Some((1..=256, true, _))),
        "retained rows or bytes exceeded budget",
    )
}

fn check_descriptor(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.link_refused && matches!(w.budget, Some((_, _, true))),
        "descriptor or reopen safety",
    )
}

fn authorized_snapshot(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(w.read(&[]).status == 200, "authorized reader")
}

fn refused_origins(w: &mut World, _: &[String]) -> Result<(), String> {
    for h in [
        ("CF-Connecting-IP", "192.0.2.1"),
        ("Origin", ORIGIN),
        ("Host", "localhost"),
    ] {
        w.replies.push(w.read(&[h]));
    }
    Ok(())
}

fn check_reader_gate(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.clock_reads.load(Ordering::SeqCst) == 1
            && w.replies
                .iter()
                .all(|r| r.status == 403 && r.body["error"] == "local_reader_required"),
        "local reader admission",
    )
}

fn oauth_service(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(w.fixture.app.oauth.is_some(), "OAuth service")
}

fn exchange_bad_code(w: &mut World, _: &[String]) -> Result<(), String> {
    let code = issue_code(&w.fixture);
    w.replies.push(w.exchange(
        &code,
        "another-well-formed-but-incorrect-43-character-verifier",
    ));
    w.replies.push(w.exchange(&code, VERIFIER));
    let mut params = authorize();
    params.insert("code_challenge_method".into(), "plain".into());
    w.replies.push(w.fixture.send(
        "GET",
        &format!("/oauth/authorize?{}", encode(params)),
        &[],
        "",
    ));
    Ok(())
}

fn check_no_grants(w: &mut World, _: &[String]) -> Result<(), String> {
    let conn = rusqlite::Connection::open(w.fixture.path.join("state.sqlite3")).unwrap();
    let grants: i64 = conn
        .query_row("SELECT count(*) FROM grants", [], |r| r.get(0))
        .unwrap();
    ensure(
        w.replies[..2]
            .iter()
            .all(|r| r.status == 400 && r.body["error"] == "invalid_grant")
            && w.replies[2].status == 302
            && header(&w.replies[2], "Location")
                .starts_with(&format!("{CALLBACK}?error=invalid_request"))
            && grants == 0,
        "PKCE refusal, replay or downgrade",
    )
}

fn valid_bearer(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        rpc(w.fixture.app.clone(), &w.token, "heartbeat", json!({})).status == 200,
        "valid bearer",
    )
}

fn submit_invalid_bearers(w: &mut World, _: &[String]) -> Result<(), String> {
    let path = w.fixture.path.join("tokens.json");
    let original: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for (field, value) in [
        ("expires_at", iso_from_epoch(150)),
        ("revoked_at", iso_from_epoch(150)),
    ] {
        let mut store = original.clone();
        store["tokens"][0][field] = json!(value);
        let next = path.with_extension("next");
        write_private(&next, store);
        std::fs::rename(next, &path).unwrap();
        w.replies.push(rpc(
            w.fixture.app.clone(),
            &w.token,
            "forge.work_cancel",
            cancel(TASK),
        ));
    }
    w.replies.push(rpc(
        w.fixture.app.clone(),
        &generate_token().1,
        "query",
        json!({"sql":"SELECT 1"}),
    ));
    Ok(())
}

fn check_no_dispatch(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.replies.iter().all(|r| r.status == 401) && w.no_egress(),
        "denied credentials reached a provider",
    )
}

fn credential_stores(w: &mut World, _: &[String]) -> Result<(), String> {
    ensure(
        w.fixture.app.oauth.is_some() && !w.static_id.is_empty(),
        "credential stores",
    )
}

fn concurrent_calls(w: &mut World, _: &[String]) -> Result<(), String> {
    let code = issue_code(&w.fixture);
    let reply = w.exchange(&code, VERIFIER);
    let access = reply.body["access_token"]
        .as_str()
        .ok_or("OAuth bearer absent")?
        .to_string();
    let barrier = Barrier::new(2);
    w.replies = std::thread::scope(|s| {
        let pending = [(w.token.clone(), TASK), (access, SECOND)].map(|(token, id)| {
            let app = w.fixture.app.clone();
            let gate = &barrier;
            s.spawn(move || {
                gate.wait();
                rpc(app, &token, "forge.work_cancel", cancel(id))
            })
        });
        pending.into_iter().map(|h| h.join().unwrap()).collect()
    });
    Ok(())
}

fn check_subject_binding(w: &mut World, _: &[String]) -> Result<(), String> {
    let received = w.runner.0.lock().unwrap();
    ensure(
        received.len() == 2
            && [
                (TASK, format!("static:{}", w.static_id)),
                (SECOND, format!("oauth:{CLIENT}")),
            ]
            .iter()
            .enumerate()
            .all(|(i, (id, sub))| {
                let key = sha256_hex(
                    json!([
                        "forge-mcp-control-v1",
                        sub,
                        "forge.work_cancel",
                        "shared-key"
                    ])
                    .to_string()
                    .as_bytes(),
                );
                received.get(*id) == Some(&key)
                    && w.replies[i].status == 200
                    && w.replies[i].body["result"]["structuredContent"]["task_id"] == *id
            }),
        "concurrent subject or runner key mismatch",
    )
}

#[test]
fn authenticated_presence_and_credentials_over_loopback() {
    let steps = Steps::<World>::new()
        .given("the MCP presence store can record authenticated client heartbeats in a mode-0600 SQLite table", private_file)
        .when("an administrator-mapped client sends a heartbeat every 60 seconds and then stops for 181 seconds", send_heartbeats)
        .then("the client shows as present during the active window and transitions to stale after 180 seconds", check_freshness)
        .then("recording presence never advertises task-execution readiness or writes to PostgreSQL", check_effects)
        .given("the MCP presence store can cap retained rows at 16 agents and 256 SQLite pages", declared_agents)
        .when("17 distinct agent identities attempt to record presence or exceed the page budget", fill_store)
        .then("the store evicts the oldest stale entry or refuses unbounded growth within the 1 MiB ceiling", check_budget)
        .then("the database file is opened with symlink-refusal and close-on-exec flags", check_descriptor)
        .given("the internal agent-presence endpoint can inspect socket origin and HTTP headers", authorized_snapshot)
        .when("a request arrives carrying CF-Connecting-IP, an Origin header, or duplicate Host headers", refused_origins)
        .then("the endpoint rejects the request before reading the SQLite presence table", check_reader_gate)
        .given("the MCP OAuth service can verify PKCE S256 code challenges against issued authorization codes", oauth_service)
        .when("a client exchanges an authorization code with a wrong verifier or plain downgrade method", exchange_bad_code)
        .then("token issuance is denied and the authorization code cannot be reused", check_no_grants)
        .given("the MCP authenticator can validate static bearer tokens and their active grants", valid_bearer)
        .when("a caller presents an expired, revoked, or unknown bearer token", submit_invalid_bearers)
        .then("the gateway returns unauthorized with zero database or runner calls", check_no_dispatch)
        .given("the MCP gateway can bind each verified token or OAuth grant to one canonical principal", credential_stores)
        .when("two callers invoke MCP tools concurrently under different principals", concurrent_calls)
        .then("each request executes strictly under its own subject scope and idempotency namespace", check_subject_binding);
    let feature = include_str!("../../forge-mcp-db/features/agent_presence_and_auth.feature");
    assert_eq!(verify(feature, &steps).unwrap().scenarios, 6);
}
