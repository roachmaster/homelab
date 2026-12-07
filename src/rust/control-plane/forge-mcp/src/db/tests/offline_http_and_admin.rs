//! Offline integration coverage for `forge-mcp-db` `http::handle_connection`,
//! `app::json_value`/`tools_json`, `config::load_config`, and `Backend::with_client`.

use forge_core::io_client::IoClient;
use forge_mcp::db::app::{json_value, tools_json, Authenticator, McpApp, MCP_PATH};
use forge_mcp::db::auth::{FailureLimiter, Principal};
use forge_mcp::db::backend::{Backend, Cell, Param, QueryOutcome, SqlQueryRequest, ToolError};
use forge_mcp::db::config::load_config;
use forge_mcp::db::http::handle_connection;
use serde_json::json;
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

struct StubQuery;
impl IoClient for StubQuery {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;
    fn execute(&self, req: SqlQueryRequest) -> Result<QueryOutcome, ToolError> {
        let _ = req.sql;
        Ok(QueryOutcome {
            columns: vec!["table_schema".into(), "table_name".into()],
            rows: vec![vec![
                Cell::Text("public".into()),
                Cell::Text("tasks".into()),
            ]],
            has_more: false,
        })
    }
}

struct StaticAllowAuth;
impl Authenticator for StaticAllowAuth {
    fn authenticate(&self, headers: &[(String, String)]) -> Option<Principal> {
        let authed = headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == "Bearer good-tok");
        if authed {
            let mut scopes = BTreeSet::new();
            scopes.insert("read".into());
            Some(Principal {
                token_id: "0123456789ab".into(),
                name: "offline-client".into(),
                scopes,
                subject: Some("static:0123456789ab".into()),
            })
        } else {
            None
        }
    }
    fn error(&self) -> Option<String> {
        None
    }
}

#[test]
fn mcp_http_handle_connection_and_backend_cover_offline_routes() {
    let dir = temp_dir("forge-mcp-http");
    std::fs::create_dir_all(&dir).unwrap();
    let cfg_path = dir.join("server.json");
    let tok_path = dir.join("tokens.json");
    std::fs::write(&tok_path, r#"{"version":1,"tokens":[]}"#).unwrap();
    std::fs::write(
        &cfg_path,
        json!({
            "token_file": tok_path.to_str().unwrap(),
            "allowed_hosts": ["127.0.0.1", "localhost"],
            "max_rows": 100,
            "default_page_size": 50
        })
        .to_string(),
    )
    .unwrap();

    let cfg = Arc::new(load_config(cfg_path.to_str().unwrap()).unwrap());
    let backend = Backend::with_client(Arc::new(StubQuery));
    let _ = backend
        .run(
            "SELECT 1",
            &[Param::Int(1), Param::Text(Some("x".into()))],
            10,
            0,
            false,
        )
        .unwrap();
    let app = Arc::new(McpApp::new(
        cfg,
        Arc::new(StaticAllowAuth),
        backend,
        Arc::new(FailureLimiter::default()),
    ));

    let _ = tools_json();
    let _ = json_value(&Cell::Null, 32);
    let _ = json_value(&Cell::Bool(true), 32);
    let _ = json_value(&Cell::Float(1.5), 32);
    let _ = json_value(&Cell::Bytes(vec![0xaa, 0xbb]), 32);
    let _ = json_value(&Cell::Array(vec![Cell::Int(7)]), 32);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        for _ in 0..4 {
            let (sock, _) = listener.accept().unwrap();
            handle_connection(sock, Arc::clone(&app));
        }
    });

    let send = |raw: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
        s.write_all(raw.as_bytes()).unwrap();
        let _ = s.flush();
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    // 1. Unauthorized POST /mcp
    let unauth = send(&format!(
        "POST {MCP_PATH} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    ));
    assert!(unauth.contains("401"));

    // 2. Authorized JSON-RPC initialize
    let init_body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
    let init = send(&format!(
        "POST {MCP_PATH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer good-tok\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{init_body}",
        init_body.len()
    ));
    assert!(init.contains("200"));

    // 3. Authorized JSON-RPC tools/list
    let list_body = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#;
    let listed = send(&format!(
        "POST {MCP_PATH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer good-tok\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list_body}",
        list_body.len()
    ));
    assert!(listed.contains("list_tables"));

    // 4. Disallowed Host header fails closed with 421
    let bad_host = send(&format!(
        "GET {MCP_PATH} HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n"
    ));
    assert!(bad_host.contains("421"));

    let _ = srv.join();
    let _ = std::fs::remove_dir_all(&dir);
}
