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

#[test]
fn hello_service_binary_applies_env_overlay_and_stops_on_sigint() {
    use std::net::TcpListener;
    use std::process::{Command, Stdio};

    let bin = env!("CARGO_BIN_EXE_forge-hello-service");

    // Invalid FORGE_BIND_ADDR fails closed
    let mut bad = Command::new(bin);
    bad.stdin(Stdio::null())
        .env_clear()
        .env("FORGE_BIND_ADDR", "not-an-addr");
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        bad.env("LLVM_PROFILE_FILE", p);
    }
    let bad_out = bad.output().unwrap();
    assert!(!bad_out.status.success());

    // Reserve a free loopback port, drop listener, launch binary with env overlay
    let probe = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = probe.local_addr().unwrap();
    drop(probe);

    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_clear()
        .env("FORGE_BIND_ADDR", addr.to_string())
        .env("FORGE_SERVICE_NAME", "q17-hello")
        .env("FORGE_RELEASE_ID", "rel-q17-99");
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    let mut child = cmd.spawn().expect("spawn forge-hello-service");

    let mut body = None;
    for _ in 0..60 {
        if let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = stream.write_all(b"GET /hello HTTP/1.1\r\nHost: localhost\r\n\r\n");
            let mut raw = String::new();
            if stream.read_to_string(&mut raw).is_ok() {
                if let Some((_, b)) = raw.split_once("\r\n\r\n") {
                    body = Some(b.to_string());
                    break;
                }
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
    let payload: Value = serde_json::from_str(&body.expect("hello response")).unwrap();
    assert_eq!(payload["service"], "q17-hello");
    assert_eq!(payload["release_id"], "rel-q17-99");

    // Clean shutdown via SIGINT
    let _ = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status();
    let status = child.wait().unwrap();
    assert!(status.success(), "expected clean SIGINT exit, got {status:?}");
}
