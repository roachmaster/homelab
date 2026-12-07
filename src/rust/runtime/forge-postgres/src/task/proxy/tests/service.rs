//! Proxy HTTP framing and authorization over owned loopback streams.

use super::*;
use crate::proxy::tests::ConfigFixture;
fn parse(raw: &[u8]) -> Result<Request, ProxyError> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut writer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut reader, _) = listener.accept().unwrap();
    writer.write_all(raw).unwrap();
    writer.shutdown(std::net::Shutdown::Write).unwrap();
    request(&mut reader)
}
#[test]
fn request_framing_is_closed_and_bounded() {
    for raw in [
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1048577\r\n\r\n",
 "POST /v1/operation HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nContent-Length: 20\r\n\r\n{}",
 "POST /v1/operation HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer first\r\nAuthorization: Bearer second\r\n\r\n"
] {assert!(parse(raw.as_bytes()).is_err());}
    assert_eq!(
        parse(b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap()
            .path,
        "/health"
    );
}

fn send(proxy: &Proxy, hub: &Notifications, raw: &[u8]) -> (u16, Value) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let timeout = Some(Duration::from_secs(2));
    client.set_read_timeout(timeout).unwrap();
    client.set_write_timeout(timeout).unwrap();
    let (server, _) = listener.accept().unwrap();
    client.write_all(raw).unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    handle(proxy, hub, server);
    let mut response = String::new();
    client.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(head.lines().any(|line| line == "Cache-Control: no-store"));
    assert!(head
        .lines()
        .any(|line| line == format!("Content-Length: {}", body.len())));
    (status, serde_json::from_str(body).unwrap())
}

fn call(
    proxy: &Proxy,
    hub: &Notifications,
    path: &str,
    token: &str,
    content_type: &str,
    body: &str,
) -> (u16, Value) {
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    send(proxy, hub, request.as_bytes())
}

#[test]
fn http_proxy_rejects_authentication_document_and_role_errors_before_sql() {
    let fixture = ConfigFixture::new("/owned-fixture/nonexistent-database");
    let proxy = fixture.ready();
    let hub = Notifications::new();
    let coordinator = format!("{:064x}", 1);
    let gpu = format!("{:064x}", 4);
    let operation = r#"{"operation":"read.forge_agent.coding_tasks","args":{}}"#;
    for (token, content_type, body, status, code) in [
        ("wrong", "application/json", operation, 401, "unauthorized"),
        (
            coordinator.as_str(),
            "text/plain",
            operation,
            400,
            "invalid_argument",
        ),
        (
            coordinator.as_str(),
            "application/json",
            r#"{"operation":"x","operation":"y"}"#,
            400,
            "invalid_argument",
        ),
        (
            coordinator.as_str(),
            "application/json",
            r#"{"operation":"x","extra":true}"#,
            400,
            "invalid_argument",
        ),
        (
            gpu.as_str(),
            "application/json",
            operation,
            403,
            "not_allowed",
        ),
    ] {
        let actual = call(&proxy, &hub, "/v1/operation", token, content_type, body);
        assert_eq!(actual, (status, json!({"error":code})));
    }

    // /health returns 503 when DB is unavailable; invalid path/method/headers/notifications errors return 400/401
    let (h_status, h_body) = send(
        &proxy,
        &hub,
        b"GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!(h_status, 503);
    assert_eq!(h_body["db"], "unavailable");

    let (nf_status, nf_body) = call(
        &proxy,
        &hub,
        "/other",
        coordinator.as_str(),
        "application/json",
        operation,
    );
    assert_eq!(
        (nf_status, nf_body),
        (400, json!({"error": "invalid_argument"}))
    );

    let (n1_s, n1_b) = call(
        &proxy,
        &hub,
        "/v1/notifications",
        coordinator.as_str(),
        "application/json",
        r#"{"channel":"bad","extra":1}"#,
    );
    assert_eq!((n1_s, n1_b), (400, json!({"error": "invalid_argument"})));

    let (n2_s, n2_b) = call(
        &proxy,
        &hub,
        "/v1/notifications",
        coordinator.as_str(),
        "application/json",
        r#"{"channel":"ok","timeout_seconds":"bad"}"#,
    );
    assert_eq!((n2_s, n2_b), (400, json!({"error": "invalid_argument"})));

    let (m_s, m_b) = send(
        &proxy,
        &hub,
        b"POST /v1/operation HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert_eq!((m_s, m_b), (400, json!({"error": "invalid_argument"})));

    assert!(ProxyServer::start(Arc::new(proxy)).is_err());

    // Cover ProxyError codes/HTTP statuses/Display and plan catalog metadata
    for err in [
        ProxyError::Config,
        ProxyError::Unauthorized,
        ProxyError::Forbidden,
        ProxyError::Invalid,
        ProxyError::Database,
        ProxyError::TooLarge,
        ProxyError::Busy,
        ProxyError::Closed,
    ] {
        assert!(!err.code().is_empty());
        assert!(err.status() >= 400);
        assert_eq!(err.to_string(), err.code());
    }
    assert!(super::super::plan::catalog().is_object());
}

#[path = "query.rs"]
mod query_tests;
