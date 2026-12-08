//! Offline integration tests for `forge-ci-service` (`SupervisorEngine`, loopback HTTP
//! dispatch/history/health/auth, `ServiceConfig` validation, and CLI entrypoint).

use forge_ci::service::bridge::{
    ROUTE_CANCEL, ROUTE_HISTORY, ROUTE_PIPELINE_PLAN, ROUTE_RESULT, ROUTE_SHADOW_COMPARE,
    ROUTE_STATUS, ROUTE_SUBMIT,
};
use forge_ci::service::config::{load_config_file, ServiceConfig, ServiceMode};
use forge_ci::service::http::{bind_loopback, serve};
use forge_ci::service::supervisor::SupervisorEngine;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig, FacadeProvider};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::process::{ExitStatus, MemoryProcessSession, StreamEvent, StreamKind};
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn memory_facade(fs: MemoryFsClient, session: MemoryProcessSession) -> FacadeProvider {
    let cfg = FacadeConfig::empty()
        .with_fs(CoreMode::memory(fs))
        .with_process_session(CoreMode::memory(session));
    let frozen = Registry::new()
        .register(register_clients(cfg).expect("register"))
        .expect("group")
        .freeze()
        .expect("freeze");
    let ((), factory) = frozen.into_factories();
    factory.create().expect("facade")
}

fn send_http(addr: std::net::SocketAddr, raw_req: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).expect("connect");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    stream.write_all(raw_req.as_bytes()).expect("write");
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
    let mut raw = String::new();
    stream.read_to_string(&mut raw).expect("read");
    let status = raw
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = raw
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (status, body)
}

#[test]
fn ci_service_supervisor_and_http_serve_dispatch_history_and_errors_offline() {
    let fs = MemoryFsClient::new();
    let state_dir = PathBuf::from("/ci-state");
    let results_root = PathBuf::from("/ci-results");
    fs.seed_dir(&state_dir);
    fs.seed_dir(&results_root);

    // Pre-seed one receipt so the worker verifies cleanly when executed
    let action_uuid = "11111111-1111-4111-8111-111111111111";
    fs.seed_file(
        results_root.join(format!("{action_uuid}.json")),
        br#"{"status":"passed","manifest_sha256":"abc"}"#,
    );

    let session = MemoryProcessSession::new();
    session.push_session(
        vec![
            (StreamKind::Stdout, StreamEvent::Chunk(b"line1\n".to_vec())),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );

    let facade = memory_facade(fs.clone(), session);
    let token = "tok-0123456789abcdef0123456789abcdef".to_string();
    let cfg = ServiceConfig {
        mode: ServiceMode::Verification,
        policy_sha256: forge_ci_common::native_policy::native_policy_sha256(),
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        bearer_token: token.clone(),
        state_dir: state_dir.clone(),
        results_root,
        check_command: vec!["/usr/local/bin/forge-native-ci-check".into()],
        timeout_seconds: 60,
        max_output_bytes: 64 * 1024,
        max_retained_log_bytes: 1024 * 1024,
        max_retained_logs: 4,
        max_history_entries: 50,
        shutdown_grace_seconds: 1,
    };
    let engine = SupervisorEngine::start(cfg, facade).expect("start supervisor");

    let (listener, addr) = bind_loopback("127.0.0.1:0".parse().unwrap()).unwrap();
    assert!(bind_loopback("10.0.0.1:8080".parse().unwrap()).is_err());

    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = Arc::clone(&stop);
    let eng_srv = Arc::clone(&engine);
    let tok_srv = Arc::new(token.clone());
    let srv = std::thread::spawn(move || serve(listener, eng_srv, tok_srv, stop_srv));

    // /readyz without auth -> 200
    let (s, _) = send_http(addr, "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert_eq!(s, 200);

    // /health unauthenticated -> 401; authenticated -> 200
    let (s, _) = send_http(addr, "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert_eq!(s, 401);
    let (s, body) = send_http(
        addr,
        &format!(
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"
        ),
    );
    assert_eq!(s, 200);
    let hv: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(hv["ready"], json!(true));

    // Method not allowed & 404
    let (s, _) = send_http(
        addr,
        &format!("GET /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"),
    );
    assert_eq!(s, 405);
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /v1/history HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"
        ),
    );
    assert_eq!(s, 405);
    let (s, _) = send_http(
        addr,
        &format!("GET /nope HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"),
    );
    assert_eq!(s, 404);

    // Submit over POST /forge/v1/dispatch
    let submit_body = json!({
        "action_id": action_uuid,
        "branch_scope": "main",
        "verification_profile": forge_ci_common::native_policy::NATIVE_PROFILE,
        "gate_manifest_sha256": null
    })
    .to_string();
    let (s, sub_resp) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_SUBMIT}\r\nForge-Request-Id: req-sub-1\r\nForge-Correlation-Id: corr-1\r\nContent-Length: {}\r\n\r\n{}",
            submit_body.len(),
            submit_body
        ),
    );
    assert!(
        s == 202 || s == 200,
        "unexpected submit status {s}: {sub_resp}"
    );

    std::thread::sleep(Duration::from_millis(80));

    // Status, Result, History (JSON + HTML + bad query), ShadowCompare, Cancel, PipelinePlan
    let status_body = json!({"action_id": action_uuid}).to_string();
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_STATUS}\r\nForge-Request-Id: req-st-1\r\nContent-Length: {}\r\n\r\n{}",
            status_body.len(),
            status_body
        ),
    );
    assert_eq!(s, 200);

    let result_body = json!({"action_id": action_uuid, "include_output": true}).to_string();
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_RESULT}\r\nForge-Request-Id: req-res-1\r\nContent-Length: {}\r\n\r\n{}",
            result_body.len(),
            result_body
        ),
    );
    assert_eq!(s, 200);

    let hist_body = json!({"limit": 10}).to_string();
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_HISTORY}\r\nForge-Request-Id: req-hist-1\r\nContent-Length: {}\r\n\r\n{}",
            hist_body.len(),
            hist_body
        ),
    );
    assert_eq!(s, 200);

    let (s, html) = send_http(
        addr,
        &format!(
            "GET /v1/history?limit=5&branch_scope=feature/agy HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nAccept: text/html\r\n\r\n"
        ),
    );
    assert_eq!(s, 200);
    assert!(html.contains("Forge CI Verifier History"));

    let (s, _) = send_http(
        addr,
        &format!(
            "GET /v1/history?bad=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\n\r\n"
        ),
    );
    assert_eq!(s, 400);

    let cancel_body = json!({"run_number": 999}).to_string();
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_CANCEL}\r\nForge-Request-Id: req-can-1\r\nContent-Length: {}\r\n\r\n{}",
            cancel_body.len(),
            cancel_body
        ),
    );
    assert_eq!(s, 404);

    let shadow_body = json!({
        "run_number": 1,
        "jenkins": { "passed": true, "summary": "ok" }
    })
    .to_string();
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_SHADOW_COMPARE}\r\nForge-Request-Id: req-sh-1\r\nContent-Length: {}\r\n\r\n{}",
            shadow_body.len(),
            shadow_body
        ),
    );
    assert!(s == 200 || s == 400);

    let plan_body = json!({"scope": "main"}).to_string();
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_PIPELINE_PLAN}\r\nForge-Request-Id: req-pl-1\r\nContent-Length: {}\r\n\r\n{}",
            plan_body.len(),
            plan_body
        ),
    );
    assert!(s == 200 || s == 400);

    // Header/content-type/JSON error paths
    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: text/plain\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_HISTORY}\r\nForge-Request-Id: req-ct\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 415);

    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 2\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_HISTORY}\r\nForge-Request-Id: req-ev\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400);

    let (s, _) = send_http(
        addr,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: unknown.dest\r\nForge-Request-Id: req-unk\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 404);

    let _ = engine.read_output(999);
    let _ = engine.history(Some(5), None, None);
    let _ = engine.stats();

    stop.store(true, Ordering::SeqCst);
    engine.stop();
    let _ = srv.join();
}

#[test]
fn ci_service_config_and_cli_reject_invalid_inputs_offline() {
    let fs_mem = MemoryFsClient::new();
    let cfg_path = PathBuf::from("/etc/forge/ci-service.json");
    let tok_path = PathBuf::from("/etc/forge/ci.token");
    fs_mem.seed_file(&tok_path, b"0123456789abcdef0123456789abcdef\n");
    fs_mem.seed_file(
        &cfg_path,
        serde_json::to_vec(&json!({
            "mode": "planning",
            "bind_addr": "127.0.0.1:0",
            "state_dir": "/var/lib/ci-state",
            "results_root": "/var/lib/ci-results",
            "token_file": tok_path,
        }))
        .unwrap(),
    );
    let fs = FsService::from_io(fs_mem);
    let loaded = load_config_file(&fs, &cfg_path).unwrap();
    assert_eq!(loaded.mode, ServiceMode::Planning);
    assert!(load_config_file(&fs, PathBuf::from("/missing.json").as_path()).is_err());

    let bin = env!("CARGO_BIN_EXE_forge-ci-service");
    for args in [
        vec![],
        vec!["--config"],
        vec!["--config", "/a", "extra"],
        vec!["--unknown"],
        vec!["--config", "/nonexistent-ci-service.json"],
    ] {
        let mut cmd = Command::new(bin);
        cmd.stdin(Stdio::null()).env_clear().args(&args);
        if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
            cmd.env("LLVM_PROFILE_FILE", p);
        }
        assert!(!cmd.output().unwrap().status.success());
    }
}
