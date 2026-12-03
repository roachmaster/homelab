//! Loopback HTTP contract tests for `forge-hello-service`.

use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use forge_hello_service::{boot, parse_args, HelloConfig};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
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

#[test]
fn boot_defers_the_listener_until_creation() {
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let cfg = HelloConfig {
        bind_addr: occupied.local_addr().unwrap(),
        ..HelloConfig::default()
    };
    let frozen = Registry::new()
        .register(boot::register(cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factory) = frozen.into_factories();
    assert!(matches!(factory.create(), Err(error) if error.starts_with("bind ")));
    let addr = occupied.local_addr().unwrap();
    drop(occupied);
    let server = factory.create().unwrap();
    assert_eq!(server.addr(), addr);
}

#[test]
fn parse_args_validates_inputs() {
    let args = vec![
        "--bind".into(),
        "127.0.0.1:9090".into(),
        "--release-id".into(),
        "rel-1".into(),
    ];
    let cfg = parse_args(&args).unwrap();
    assert_eq!(cfg.bind_addr, "127.0.0.1:9090".parse().unwrap());
    assert_eq!(cfg.release_id, "rel-1");
    assert!(parse_args(&["--unknown".into()]).is_err());
}
