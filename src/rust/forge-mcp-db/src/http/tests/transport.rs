use super::super::*;
use crate::app::Authenticator;
use crate::auth::FailureLimiter;
use crate::backend::Backend;
use crate::config::load_config;
use std::io::Read;
use std::net::Shutdown;
use std::sync::atomic::{AtomicUsize, Ordering};

const TOKEN: &str = "Bearer fixture-reader";
const HOST: &str = "mcp.fixture";
const ORIGIN: &str = "https://portal.fixture";

#[derive(Default)]
struct AuthFixture(AtomicUsize);

impl Authenticator for AuthFixture {
    fn authenticate(&self, headers: &[(String, String)]) -> Option<Principal> {
        self.0.fetch_add(1, Ordering::SeqCst);
        (header_get_all(headers, "Authorization") == [TOKEN]).then(|| Principal {
            token_id: "bbbbbbbbbbbb".into(),
            name: "Fixture Reader".into(),
            scopes: ["read".into()].into(),
            subject: Some("static:bbbbbbbbbbbb".into()),
        })
    }

    fn error(&self) -> Option<String> {
        None
    }
}

fn application(writer: bool, failures: i64) -> (Arc<McpApp>, Arc<AuthFixture>) {
    let mut config = json!({"allowed_hosts":[HOST], "allowed_origins":[ORIGIN]});
    if writer {
        config["postgres_admin"] = json!({
            "dsn":"host=/nonexistent-forge-test-socket dbname=fixture user=fixture",
            "grants":[{"subject":"static:aaaaaaaaaaaa","target":{"schema":"mcp_api","table":"notes"},"destinations":["postgres.row.delete"]}]
        });
    }
    let path = std::env::temp_dir().join(format!(
        "forge-http-test-{}.json",
        crate::util::token_hex(16)
    ));
    std::fs::write(&path, config.to_string()).unwrap();
    let parsed = load_config(path.to_str().unwrap());
    std::fs::remove_file(path).unwrap();
    let auth = Arc::new(AuthFixture::default());
    (
        Arc::new(McpApp::new(
            Arc::new(parsed.unwrap()),
            auth.clone(),
            Backend::new(
                "host=/nonexistent-forge-test-socket dbname=fixture user=fixture".into(),
                10,
            ),
            Arc::new(FailureLimiter::new(failures, 60, 90, 120)),
        )),
        auth,
    )
}

struct Reply {
    status: u16,
    head: String,
    body: Value,
}

fn transact(app: Arc<McpApp>, requests: &[String]) -> Vec<Reply> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let (server, _) = listener.accept().unwrap();
    let worker = std::thread::spawn(move || handle_connection(server, app));
    for request in requests {
        client.write_all(request.as_bytes()).unwrap();
    }
    client.shutdown(Shutdown::Write).unwrap();
    let mut bytes = Vec::new();
    client.read_to_end(&mut bytes).unwrap();
    worker.join().unwrap();
    let mut bytes = bytes.as_slice();
    let mut replies = Vec::new();
    while !bytes.is_empty() {
        let end = bytes
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
            .unwrap();
        let head = std::str::from_utf8(&bytes[..end]).unwrap().to_owned();
        let status = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let len: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length: "))
            .unwrap()
            .parse()
            .unwrap();
        let body = &bytes[end + 4..end + 4 + len];
        let html = head
            .lines()
            .any(|line| line.starts_with("Content-Type: text/html"));
        replies.push(Reply {
            status,
            head,
            body: if body.is_empty() {
                Value::Null
            } else if html {
                Value::String(std::str::from_utf8(body).unwrap().into())
            } else {
                serde_json::from_slice(body).unwrap()
            },
        });
        bytes = &bytes[end + 4 + len..];
    }
    replies
}

fn request(method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut raw = format!(
        "{method} {path} HTTP/1.1\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    raw.push_str("\r\n");
    raw.push_str(body);
    raw
}

fn authenticated() -> [(&'static str, &'static str); 3] {
    [
        ("Host", HOST),
        ("Authorization", TOKEN),
        ("Content-Type", "application/json"),
    ]
}

#[test]
fn host_and_origin_checks_precede_authentication_and_health_is_public() {
    let (app, auth) = application(false, 5);
    for (headers, status, error) in [
        (vec![], 400, "invalid_host"),
        (vec![("Host", "another.fixture")], 421, "invalid_host"),
        (
            vec![("Host", HOST), ("Origin", "https://another.fixture")],
            403,
            "origin_not_allowed",
        ),
    ] {
        let reply = transact(app.clone(), &[request("GET", "/healthz", &headers, "")]).remove(0);
        assert_eq!(reply.status, status);
        assert_eq!(reply.body["error"], error);
        assert!(reply.head.contains("Connection: close"));
    }
    let healthy = transact(
        app,
        &[request(
            "GET",
            "/healthz",
            &[("Host", HOST), ("Origin", ORIGIN)],
            "",
        )],
    )
    .remove(0);
    assert_eq!(
        (healthy.status, healthy.body),
        (200, json!({"status":"ok"}))
    );
    assert_eq!(auth.0.load(Ordering::SeqCst), 0);
}

#[test]
fn rejected_requests_drain_their_bodies_before_the_next_request() {
    let (app, auth) = application(false, 5);
    let refused = request(
        "POST",
        MCP_PATH,
        &[
            ("Host", HOST),
            ("Authorization", TOKEN),
            ("Content-Type", "text/plain"),
        ],
        "discard fixture bytes",
    );
    let ping = request(
        "POST",
        MCP_PATH,
        &authenticated(),
        r#"{"jsonrpc":"2.0","method":"ping","id":17}"#,
    );
    let replies = transact(app, &[refused, ping]);
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].status, 415);
    assert_eq!(replies[0].body["error"]["code"], -32700);
    assert_eq!(replies[1].status, 200);
    assert_eq!(
        replies[1].body,
        json!({"jsonrpc":"2.0","id":17,"result":{}})
    );
    assert_eq!(auth.0.load(Ordering::SeqCst), 2);
}

#[test]
fn correctly_framed_notifications_and_client_responses_are_accepted_without_a_reply_body() {
    let (app, _) = application(false, 5);
    let rpc = [
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":12,"result":{}}"#,
        r#"{"jsonrpc":"2.0","id":13,"method":"initialize","params":{"protocolVersion":"unknown"}}"#,
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/list"}"#,
    ];
    let requests = rpc.map(|body| request("POST", MCP_PATH, &authenticated(), body));
    let replies = transact(app, &requests);
    assert_eq!(replies.len(), 4);
    for response in &replies[..2] {
        assert_eq!(response.status, 202);
        assert!(response.body.is_null());
        assert!(response.head.contains("Content-Length: 0"));
    }
    assert_eq!(
        replies[2].body["result"]["protocolVersion"],
        PROTOCOL_VERSIONS[0]
    );
    let tools = replies[3].body["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|tool| tool["name"] == "get_task"));
    assert!(tools.iter().all(|tool| tool["name"] != "forge.work_submit"));
}

#[test]
fn malformed_rpc_preserves_transport_and_application_error_boundaries() {
    let (app, _) = application(false, 5);
    let samples = [
        ("null", 200, -32600),
        ("[{}]", 400, -32600),
        ("{", 400, -32700),
        (
            r#"{"jsonrpc":"2.0","id":9,"method":"missing"}"#,
            200,
            -32601,
        ),
        (
            r#"{"jsonrpc":"2.0","id":10,"method":"ping","params":[42]}"#,
            200,
            -32602,
        ),
    ];
    for (body, status, code) in samples {
        let reply = transact(
            app.clone(),
            &[request("POST", MCP_PATH, &authenticated(), body)],
        )
        .remove(0);
        assert_eq!(reply.status, status);
        assert_eq!(reply.body["error"]["code"], code);
    }
    let mut headers = authenticated().to_vec();
    headers.push(("MCP-Protocol-Version", "unsupported"));
    let reply = transact(app, &[request("POST", MCP_PATH, &headers, "{}")]).remove(0);
    assert_eq!(reply.status, 400);
    assert_eq!(reply.body["error"]["code"], -32600);
}

#[test]
fn failed_bearers_are_challenged_and_limited_before_another_authentication_call() {
    let (app, auth) = application(false, 2);
    for (headers, error) in [
        (vec![("Host", HOST)], "missing_token"),
        (
            vec![("Host", HOST), ("Authorization", "Bearer wrong")],
            "invalid_token",
        ),
    ] {
        let reply = transact(app.clone(), &[request("GET", MCP_PATH, &headers, "")]).remove(0);
        assert_eq!(reply.status, 401);
        assert_eq!(reply.body["error"], error);
        assert!(reply.head.contains("WWW-Authenticate: Bearer "));
    }
    let limited = transact(app, &[request("GET", MCP_PATH, &authenticated(), "")]).remove(0);
    assert_eq!(limited.status, 429);
    assert!(limited.head.contains("Retry-After: "));
    assert_eq!(auth.0.load(Ordering::SeqCst), 2);
}

#[test]
fn forge_route_rejects_invalid_framing_and_duplicate_authority_headers() {
    let (app, auth) = application(true, 5);
    for (extra, status, error) in [
        (
            "Content-Length: 0\r\nContent-Length: 0\r\n",
            400,
            "invalid_request_framing",
        ),
        (
            "Transfer-Encoding: chunked\r\n",
            400,
            "invalid_request_framing",
        ),
        ("Expect: 100-continue\r\n", 400, "invalid_request_framing"),
        ("Content-Length: 8193\r\n", 413, "request_too_large"),
        (
            "Authorization: Bearer first\r\nAuthorization: Bearer second\r\n",
            400,
            "ambiguous_request_headers",
        ),
    ] {
        let raw = format!(
            "POST {} HTTP/1.1\r\nHost: {HOST}\r\n{extra}\r\n",
            dispatch_wire::PATH
        );
        let reply = transact(app.clone(), &[raw]).remove(0);
        assert_eq!(reply.status, status);
        assert_eq!(reply.body["error"], error);
    }
    assert_eq!(auth.0.load(Ordering::SeqCst), 0);
}

#[test]
fn forge_route_checks_auth_method_content_type_and_destination_in_order() {
    let (app, _) = application(true, 5);
    for (method, headers, status, error) in [
        ("POST", vec![("Host", HOST)], 401, "missing_token"),
        ("GET", authenticated().to_vec(), 405, "method_not_allowed"),
        (
            "POST",
            vec![("Host", HOST), ("Authorization", TOKEN)],
            415,
            "expected_application_json",
        ),
    ] {
        let reply = transact(
            app.clone(),
            &[request(method, dispatch_wire::PATH, &headers, "{}")],
        )
        .remove(0);
        assert_eq!(reply.status, status);
        assert_eq!(reply.body["error"], error);
    }
    let mut headers = authenticated().to_vec();
    headers.extend([
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", "postgres.row.delete"),
        ("Forge-Request-Id", "fixture-delete"),
    ]);
    let body = r#"{"payload":{"target":{"schema":"mcp_api","table":"notes"},"key":{"id":14}}}"#;
    let denied = transact(app, &[request("POST", dispatch_wire::PATH, &headers, body)]).remove(0);
    assert_eq!(denied.status, 403, "{}", denied.body);
}

#[path = "oauth.rs"]
mod oauth;

#[path = "crud.rs"]
mod crud;

#[path = "admin.rs"]
mod admin;
