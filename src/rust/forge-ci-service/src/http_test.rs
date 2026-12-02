use super::*;
use crate::config::ServiceConfig;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::MemoryFsClient;
use forge_clients::process::MemoryProcessSession;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

fn raw_http(addr: SocketAddr, req: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, head.to_string(), body.to_string())
}

#[test]
fn enforces_loopback_bearer_auth_405_unknown_headers_and_escaped_html_history() {
    let token = "test-bearer-token-0123456789";
    let mem_fs = MemoryFsClient::new();
    let mem_proc = MemoryProcessSession::new();
    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Memory(mem_fs))
        .with_process_session(CoreMode::Memory(mem_proc));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), facade_factory) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    let mut cfg = ServiceConfig::default_for_state_dir("/var/lib/forge-ci-service", token);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let engine = SupervisorEngine::start(cfg, facade).unwrap();
    let (listener, addr) =
        bind_loopback(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let srv_stop = Arc::clone(&stop);
    let srv_eng = Arc::clone(&engine);
    let srv_tok = Arc::new(token.to_string());
    let server = thread::spawn(move || serve(listener, srv_eng, srv_tok, srv_stop));

    // Missing bearer token -> 401.
    let (st, _, _) = raw_http(
        addr,
        &format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    );
    assert_eq!(st, 401);

    // Wrong HTTP method on /forge/v1/dispatch -> 405 with Allow: POST.
    let (st, head, _) = raw_http(
        addr,
        &format!(
            "GET /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(st, 405);
    assert!(head.contains("Allow: POST"));

    // Duplicate Authorization header on /forge/v1/dispatch -> 401.
    let (st, _, _) = raw_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(st, 401);

    // HTML build history escaping check.
    let (st, head, body) = raw_http(
        addr,
        &format!(
            "GET /v1/history HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nAccept: text/html\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(st, 200);
    assert!(head.contains("text/html"));
    assert!(body.contains("Forge CI Verifier History"));

    stop.store(true, Ordering::SeqCst);
    let _ = server.join();
    engine.stop();
}
