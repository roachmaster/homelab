//! Loopback HTTP contract tests for `forge-hello-service`.

use forge_host::hello_service::{boot, HelloConfig};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::thread;
use std::time::Duration;

fn send_raw(addr: std::net::SocketAddr, request: &str) -> (u16, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    let (head, body) = buf.split_once("\r\n\r\n").unwrap();
    let code: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (code, body.to_string())
}

#[test]
fn hello_healthz_and_readyz_contract() {
    let cfg = HelloConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        release_id: "rel-test-42".to_string(),
        ..Default::default()
    };
    let server = boot::assemble(cfg).unwrap();
    let addr = server.addr();

    let runner = server.clone();
    let handle = thread::spawn(move || runner.serve_until_shutdown().unwrap());

    let (code, body) = send_raw(addr, "GET /hello HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(code, 200);
    let json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["service"], "forge-hello-service");
    assert_eq!(json["release_id"], "rel-test-42");
    assert_eq!(json["status"], "ok");

    let (code, body) = send_raw(addr, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(code, 200);
    let json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["status"], "alive");

    let (code, body) = send_raw(addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(code, 200);
    let json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["status"], "ready");

    server.set_ready(false);
    let (code, body) = send_raw(addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(code, 503);
    let json: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["status"], "not_ready");

    let (code, _) = send_raw(addr, "POST /hello HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(code, 405);

    let (code, _) = send_raw(addr, "GET /unknown HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(code, 404);

    server.shutdown();
    handle.join().unwrap();
}
