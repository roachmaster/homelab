//! Offline integration tests for `forge-ci-service` (`SupervisorEngine`, loopback HTTP
//! dispatch/history/health/auth, `ServiceConfig` validation, and CLI entrypoint).

use forge_ci::service::bridge::{
    ROUTE_CANCEL, ROUTE_HISTORY, ROUTE_PIPELINE_PLAN, ROUTE_RESULT, ROUTE_STATUS, ROUTE_SUBMIT,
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
        order2_command: None,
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

mod q17_slice4_service {
    use forge_ci::service::bridge::{
        build_bridge, CiServiceError, CiServicePayload, CiServiceResponse, HistoryQueryArgs,
        Order2Args, PipelinePlanArgs, ResultLookupArgs, RunLookupArgs, VerifiedCallerContext,
        CONTRACT_VERSION, ROUTE_CANCEL, ROUTE_HISTORY, ROUTE_PIPELINE_PLAN, ROUTE_RESULT,
        ROUTE_STATUS,
    };
    use forge_ci::service::config::{load_config_file, ServiceConfig};
    use forge_ci::service::http::{bind_loopback, serve, token_fingerprint};
    use forge_ci::service::ledger::{
        DurableLedger, EnqueueRequest, LedgerError, RunCompletion, RunStatus, Verdict,
    };
    use forge_ci::service::supervisor::SupervisorEngine;
    use forge_ci_common::native_policy::NATIVE_PROFILE;
    use forge_ci_common::order2::{Candidate, Outcome, Receipt, DESTINATION as ORDER2_DEST};
    use forge_ci_common::pipeline_policy::PipelineScope;
    use forge_clients::boot::{
        register as register_clients, CoreMode, FacadeConfig, FacadeProvider,
    };
    use forge_clients::fs::{FsError, FsOps, FsService, MemoryFsClient};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::{
        ExitStatus, MemoryProcessSession, StreamEvent, StreamKind,
    };
    use forge_core::bootstrap::Registry;
    use forge_core::bridge::DispatchError;
    use forge_core::ingress::{Envelope, Header, RouteKey};
    use forge_core::provider::Factory;
    use serde_json::{json, Value};
    use std::io::{Read, Write};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    const BEARER: &str = "0123456789abcdef0123456789abcdef";

    fn build_facade(
        fs: MemoryFsClient,
        session: MemoryProcessSession,
        proc_client: Option<MemoryProcessClient>,
    ) -> FacadeProvider {
        let mut cfg = FacadeConfig::empty()
            .with_fs(CoreMode::memory(fs))
            .with_process_session(CoreMode::memory(session));
        if let Some(pc) = proc_client {
            cfg = cfg.with_process(CoreMode::memory(pc));
        }
        let frozen = Registry::new()
            .register(register_clients(cfg).expect("register"))
            .expect("group")
            .freeze()
            .expect("freeze");
        let ((), factory) = frozen.into_factories();
        factory.create().expect("facade")
    }

    fn send_raw(port: u16, raw: &str) -> (u16, String, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        stream.write_all(raw.as_bytes()).expect("write");
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).expect("read");
        let text = String::from_utf8_lossy(&buf).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split(' ').nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head.to_string(), body.to_string())
    }

    fn wait_until_terminal(engine: &SupervisorEngine, run_number: u64, timeout: Duration) {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if let Some(rec) = engine.get_by_run(run_number) {
                if !matches!(rec.status, RunStatus::Queued | RunStatus::Running) {
                    return;
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        panic!("run {run_number} did not reach terminal state within {timeout:?}");
    }

    #[test]
    fn service_config_validation_and_env_fallback_enforce_all_bounds() {
        let fs = MemoryFsClient::new();
        let fs_svc = FsService::from_io(fs.clone());

        let cfg_path = PathBuf::from("/ci/config.json");
        let raw = json!({
            "mode": "verification",
            "bind_addr": "127.0.0.1:8792",
            "state_dir": "/ci/state",
            "results_root": "/ci/results",
            "check_command": ["/usr/local/libexec/forge-native-ci-check"]
        });
        fs.seed_file(&cfg_path, raw.to_string().as_bytes());
        std::env::remove_var("FORGE_CI_SERVICE_TOKEN");
        assert!(load_config_file(&fs_svc, &cfg_path)
            .unwrap_err()
            .to_string()
            .contains("FORGE_CI_SERVICE_TOKEN"));

        let base = ServiceConfig::default_for_state_dir("/ci/state", BEARER);
        assert!(base.validate().is_ok());

        let mut bad = base.clone();
        bad.policy_sha256 = "0".repeat(64);
        assert!(bad.validate().unwrap_err().to_string().contains("policy"));

        let mut bad = base.clone();
        bad.check_command.push("   ".into());
        assert!(bad
            .validate()
            .unwrap_err()
            .to_string()
            .contains("check_command[1]"));

        let mut bad = base.clone();
        bad.max_output_bytes = 512;
        assert!(bad
            .validate()
            .unwrap_err()
            .to_string()
            .contains("max_output_bytes"));

        let mut bad = base.clone();
        bad.max_retained_log_bytes = 1024;
        assert!(bad
            .validate()
            .unwrap_err()
            .to_string()
            .contains("log retention"));

        let mut bad = base.clone();
        bad.max_retained_logs = 0;
        assert!(bad
            .validate()
            .unwrap_err()
            .to_string()
            .contains("log retention"));

        let mut bad = base.clone();
        bad.max_history_entries = 0;
        assert!(bad
            .validate()
            .unwrap_err()
            .to_string()
            .contains("max_history_entries"));

        let mut bad = base.clone();
        bad.shutdown_grace_seconds = 0;
        assert!(bad
            .validate()
            .unwrap_err()
            .to_string()
            .contains("shutdown_grace_seconds"));

        let mut bad = base.clone();
        bad.shutdown_grace_seconds = 61;
        assert!(bad
            .validate()
            .unwrap_err()
            .to_string()
            .contains("shutdown_grace_seconds"));
    }

    #[test]
    fn durable_ledger_covers_error_types_version_clamping_and_edge_transitions() {
        assert_eq!(LedgerError::InvalidRequest("bad".into()).to_string(), "bad");
        assert_eq!(LedgerError::Conflict("dup".into()).to_string(), "dup");
        assert_eq!(LedgerError::NotFound("miss".into()).to_string(), "miss");
        let storage: LedgerError = FsError::NotFound("/x".into()).into();
        assert!(matches!(storage, LedgerError::Storage(_)));
        assert!(!storage.to_string().is_empty());

        let fs = MemoryFsClient::new();
        let fs_svc = FsService::from_io(fs.clone());
        let state_dir = Path::new("/ledger-s4");

        fs.seed_file(
            state_dir.join("ledger.json"),
            br#"{"version":999,"next_run_number":1,"queue":[],"runs":{},"action_index":{}}"#,
        );
        assert!(DurableLedger::load_or_init(&fs_svc, state_dir)
            .err()
            .expect("unsupported version")
            .to_string()
            .contains("unsupported ledger version"));

        let action_a = "11111111-1111-4abc-8def-111111111111";
        let mut fresh = DurableLedger::load_or_init(&fs_svc, Path::new("/ledger-fresh")).unwrap();
        let (rec1, created) = fresh
            .enqueue(
                &fs_svc,
                EnqueueRequest {
                    action_id: action_a.into(),
                    branch_scope: "main".into(),
                    verification_profile: NATIVE_PROFILE.into(),
                    supplied_manifest_sha256: None,
                    now_ms: 1000,
                },
            )
            .unwrap();
        assert!(created);
        assert_eq!(rec1.run_number, 1);

        assert!(matches!(
            fresh.enqueue(
                &fs_svc,
                EnqueueRequest {
                    action_id: "not-a-uuid".into(),
                    branch_scope: "main".into(),
                    verification_profile: NATIVE_PROFILE.into(),
                    supplied_manifest_sha256: None,
                    now_ms: 1001,
                },
            ),
            Err(LedgerError::InvalidRequest(_))
        ));
        assert!(matches!(
            fresh.enqueue(
                &fs_svc,
                EnqueueRequest {
                    action_id: action_a.to_uppercase(),
                    branch_scope: "main".into(),
                    verification_profile: NATIVE_PROFILE.into(),
                    supplied_manifest_sha256: None,
                    now_ms: 1001,
                },
            ),
            Err(LedgerError::InvalidRequest(_))
        ));

        let (replayed, created2) = fresh
            .enqueue(
                &fs_svc,
                EnqueueRequest {
                    action_id: action_a.into(),
                    branch_scope: "main".into(),
                    verification_profile: NATIVE_PROFILE.into(),
                    supplied_manifest_sha256: None,
                    now_ms: 1002,
                },
            )
            .unwrap();
        assert!(!created2);
        assert_eq!(replayed.run_number, 1);

        assert!(matches!(
            fresh.enqueue(
                &fs_svc,
                EnqueueRequest {
                    action_id: action_a.into(),
                    branch_scope: "branch/feature-agy".into(),
                    verification_profile: NATIVE_PROFILE.into(),
                    supplied_manifest_sha256: None,
                    now_ms: 1003,
                },
            ),
            Err(LedgerError::Conflict(_))
        ));

        let dequeued = fresh.dequeue_next(&fs_svc, 1005).unwrap().unwrap();
        assert_eq!(dequeued.status, RunStatus::Running);
        let (running_rec, immediate) = fresh.try_cancel_queued(&fs_svc, 1, 1006).unwrap();
        assert!(!immediate);
        assert_eq!(running_rec.status, RunStatus::Running);

        assert!(matches!(
            fresh.try_cancel_queued(&fs_svc, 999, 1007),
            Err(LedgerError::NotFound(_))
        ));
        assert!(matches!(
            fresh.mark_finished(
                &fs_svc,
                999,
                RunCompletion {
                    status: RunStatus::Passed,
                    verdict: Verdict::Passed,
                    cleanup_confirmed: true,
                    exit_code: Some(0),
                    failure_reason: None,
                    output_sha256: None,
                    output_bytes: 0,
                    output_truncated: false,
                    log_file: None,
                    finished_at_ms: 1008,
                },
            ),
            Err(LedgerError::NotFound(_))
        ));

        let mut saved: Value = serde_json::from_slice(
            &fs_svc
                .read_bytes(PathBuf::from("/ledger-fresh/ledger.json"))
                .unwrap(),
        )
        .unwrap();
        saved["next_run_number"] = json!(1);
        fs.seed_file(
            PathBuf::from("/ledger-clamp/ledger.json"),
            serde_json::to_vec(&saved).unwrap().as_slice(),
        );
        let clamped = DurableLedger::load_or_init(&fs_svc, Path::new("/ledger-clamp")).unwrap();
        assert_eq!(clamped.next_run_number(), 2);
    }

    #[test]
    fn bridge_covers_order2_verification_dual_id_resolution_and_error_conversions() {
        for (le, expected) in [
            (LedgerError::InvalidRequest("i".into()), "i"),
            (LedgerError::Conflict("c".into()), "c"),
            (LedgerError::NotFound("n".into()), "n"),
            (LedgerError::Storage("s".into()), "s"),
        ] {
            let ce: CiServiceError = le.into();
            assert_eq!(ce.to_string(), expected);
        }

        let valid_cand = Candidate {
            oid: "a".repeat(40),
            tree: "b".repeat(40),
        };
        let pass_receipt = Receipt {
            candidate: valid_cand.clone(),
            outcome: Outcome::Pass,
        };
        let fail_receipt = Receipt {
            candidate: valid_cand.clone(),
            outcome: Outcome::Fail {
                repro_target: "unit".into(),
                summary: "regression".into(),
                artifact_sha256: "c".repeat(64),
            },
        };
        let wrong_cand_receipt = Receipt {
            candidate: Candidate {
                oid: "f".repeat(40),
                tree: "b".repeat(40),
            },
            outcome: Outcome::Pass,
        };

        let proc_client = MemoryProcessClient::new();
        proc_client.push_exit(0, serde_json::to_vec(&pass_receipt).unwrap(), Vec::new());
        proc_client.push_exit(1, serde_json::to_vec(&fail_receipt).unwrap(), Vec::new());
        proc_client.push_exit(1, serde_json::to_vec(&pass_receipt).unwrap(), Vec::new());
        proc_client.push_exit(
            0,
            serde_json::to_vec(&wrong_cand_receipt).unwrap(),
            Vec::new(),
        );
        proc_client.push_exit(0, b"{not-json".to_vec(), Vec::new());
        proc_client.push_timeout(Duration::from_secs(1), true);

        let fs = MemoryFsClient::new();
        let facade = build_facade(fs, MemoryProcessSession::new(), Some(proc_client));
        let mut cfg = ServiceConfig::default_for_state_dir("/ci-o2", BEARER);
        cfg.order2_command = Some(PathBuf::from("/usr/local/libexec/forge-order2-check"));
        let engine = SupervisorEngine::start(cfg, facade).expect("engine");
        let bridge = build_bridge(Arc::clone(&engine)).expect("bridge");

        let dispatch_o2 = |cand: Candidate, req_id: &str| {
            let route = RouteKey::new(ORDER2_DEST, CONTRACT_VERSION).unwrap();
            let hdr = Header::new(route, req_id).unwrap();
            bridge.dispatch(
                Envelope::new(
                    hdr,
                    CiServicePayload::Order2Verify(Order2Args { candidate: cand }),
                ),
                &VerifiedCallerContext::authenticated(),
            )
        };

        assert!(matches!(
            dispatch_o2(
                Candidate {
                    oid: "short".into(),
                    tree: "b".repeat(40)
                },
                "o2-bad"
            ),
            Err(DispatchError::Handler(CiServiceError::InvalidRequest(_)))
        ));
        let ok_pass = dispatch_o2(valid_cand.clone(), "o2-1").expect("o2 pass");
        assert_eq!(
            ok_pass.payload,
            CiServiceResponse::Order2Verified {
                receipt: pass_receipt
            }
        );
        let ok_fail = dispatch_o2(valid_cand.clone(), "o2-2").expect("o2 fail");
        assert_eq!(
            ok_fail.payload,
            CiServiceResponse::Order2Verified {
                receipt: fail_receipt
            }
        );
        for req_id in ["o2-3", "o2-4", "o2-5", "o2-6"] {
            assert!(matches!(
                dispatch_o2(valid_cand.clone(), req_id),
                Err(DispatchError::Handler(CiServiceError::Storage(_)))
            ));
        }

        let engine_no_o2 = SupervisorEngine::start(
            ServiceConfig::default_for_state_dir("/ci-no-o2", BEARER),
            build_facade(MemoryFsClient::new(), MemoryProcessSession::new(), None),
        )
        .unwrap();
        let bridge_no_o2 = build_bridge(Arc::clone(&engine_no_o2)).unwrap();
        let r = RouteKey::new(ORDER2_DEST, CONTRACT_VERSION).unwrap();
        assert!(matches!(
            bridge_no_o2.dispatch(
                Envelope::new(
                    Header::new(r, "o2-none").unwrap(),
                    CiServicePayload::Order2Verify(Order2Args {
                        candidate: valid_cand
                    }),
                ),
                &VerifiedCallerContext::authenticated(),
            ),
            Err(DispatchError::Handler(CiServiceError::Storage(_)))
        ));

        let action_id = "22222222-2222-4222-8222-222222222222";
        let (rec, _) = engine_no_o2
            .submit(action_id.into(), "main".into(), NATIVE_PROFILE.into(), None)
            .unwrap();
        let status_route = RouteKey::new(ROUTE_STATUS, CONTRACT_VERSION).unwrap();
        let matched = bridge_no_o2
            .dispatch(
                Envelope::new(
                    Header::new(status_route.clone(), "st-both").unwrap(),
                    CiServicePayload::Status(RunLookupArgs {
                        run_number: Some(rec.run_number),
                        action_id: Some(action_id.into()),
                    }),
                ),
                &VerifiedCallerContext::authenticated(),
            )
            .expect("dual match");
        assert!(matches!(matched.payload, CiServiceResponse::Status { .. }));

        assert!(matches!(
            bridge_no_o2.dispatch(
                Envelope::new(
                    Header::new(status_route.clone(), "st-mismatch").unwrap(),
                    CiServicePayload::Status(RunLookupArgs {
                        run_number: Some(rec.run_number),
                        action_id: Some("33333333-3333-4333-8333-333333333333".into()),
                    }),
                ),
                &VerifiedCallerContext::authenticated(),
            ),
            Err(DispatchError::Handler(CiServiceError::InvalidRequest(_)))
        ));
        assert!(matches!(
            bridge_no_o2.dispatch(
                Envelope::new(
                    Header::new(status_route, "st-empty").unwrap(),
                    CiServicePayload::Status(RunLookupArgs {
                        run_number: None,
                        action_id: None,
                    }),
                ),
                &VerifiedCallerContext::authenticated(),
            ),
            Err(DispatchError::Handler(CiServiceError::InvalidRequest(_)))
        ));

        let plan_route = RouteKey::new(ROUTE_PIPELINE_PLAN, CONTRACT_VERSION).unwrap();
        let planned = bridge_no_o2
            .dispatch(
                Envelope::new(
                    Header::new(plan_route, "plan-1").unwrap(),
                    CiServicePayload::PipelinePlan(PipelinePlanArgs {
                        scope: PipelineScope::Main,
                    }),
                ),
                &VerifiedCallerContext::authenticated(),
            )
            .expect("pipeline plan");
        assert!(matches!(
            planned.payload,
            CiServiceResponse::PipelinePlanned { .. }
        ));

        let res_route = RouteKey::new(ROUTE_RESULT, CONTRACT_VERSION).unwrap();
        let res_no_out = bridge_no_o2
            .dispatch(
                Envelope::new(
                    Header::new(res_route, "res-1").unwrap(),
                    CiServicePayload::Result(ResultLookupArgs {
                        run_number: Some(rec.run_number),
                        action_id: None,
                        include_output: false,
                    }),
                ),
                &VerifiedCallerContext::authenticated(),
            )
            .expect("result without output");
        assert!(matches!(
            res_no_out.payload,
            CiServiceResponse::Result { output: None, .. }
        ));

        let hist_route = RouteKey::new(ROUTE_HISTORY, CONTRACT_VERSION).unwrap();
        assert!(matches!(
            bridge_no_o2.dispatch(
                Envelope::new(
                    Header::new(hist_route, "h-unauth").unwrap(),
                    CiServicePayload::History(HistoryQueryArgs::default()),
                ),
                &VerifiedCallerContext::unauthenticated(),
            ),
            Err(DispatchError::Admission(_))
        ));

        engine.stop();
        engine_no_o2.stop();
    }

    #[test]
    fn http_server_enforces_framing_content_type_query_html_and_bind_guards() {
        assert!(
            bind_loopback(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)), 0)).is_err()
        );
        assert_eq!(token_fingerprint(BEARER).len(), 12);

        let session = MemoryProcessSession::new();
        session.push_session(
            vec![
                (StreamKind::Stdout, StreamEvent::Chunk(b"hi\n".to_vec())),
                (StreamKind::Stdout, StreamEvent::Eof),
                (StreamKind::Stderr, StreamEvent::Eof),
            ],
            ExitStatus::Exited(1),
        );
        let fs = MemoryFsClient::new();
        let facade = build_facade(fs, session, None);
        let cfg = ServiceConfig::default_for_state_dir("/ci-http-s4", BEARER);
        let engine = SupervisorEngine::start(cfg, facade).unwrap();

        let (rec, _) = engine
            .submit(
                "44444444-4444-4444-8444-444444444444".into(),
                "branch/feature-agy".into(),
                NATIVE_PROFILE.into(),
                None,
            )
            .unwrap();
        wait_until_terminal(&engine, rec.run_number, Duration::from_secs(5));

        let (listener, addr) =
            bind_loopback(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let srv_stop = Arc::clone(&stop);
        let srv_eng = Arc::clone(&engine);
        let handle =
            thread::spawn(move || serve(listener, srv_eng, Arc::new(BEARER.into()), srv_stop));

        let p = addr.port();
        let (s, _, b) = send_raw(
            p,
            "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(s, 200, "{b}");

        let (s, _, _) = send_raw(
            p,
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
        );
        assert_eq!(s, 401);

        let (s, _, b) = send_raw(
            p,
            &format!(
                "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 200, "{b}");

        let (s, _, _) = send_raw(
            p,
            &format!(
                "GET /nope HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 404);
        let (s, _, _) = send_raw(
            p,
            &format!(
                "GET /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 405);
        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /v1/history HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 405);

        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 400);
        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nContent-Length: 2\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            ),
        );
        assert_eq!(s, 400);
        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nContent-Length: 99999999\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 413);
        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nContent-Length: nope\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 400);

        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_HISTORY}\r\nForge-Request-Id: h1\r\nConnection: close\r\n\r\n{{}}"
            ),
        );
        assert_eq!(s, 415);

        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: ci.unknown.route\r\nForge-Request-Id: u1\r\nConnection: close\r\n\r\n{{}}"
            ),
        );
        assert_eq!(s, 404);

        let nul_body = r#"{"arr":["a\u0000b"]}"#;
        let (s, _, _) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_HISTORY}\r\nForge-Request-Id: n1\r\nConnection: close\r\n\r\n{nul_body}",
                nul_body.len()
            ),
        );
        assert_eq!(s, 400);

        let (s, head, b) = send_raw(
            p,
            &format!(
                "GET /v1/history?limit=5&branch_scope=branch/feature-agy&status=failed HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nAccept: text/html\r\nConnection: close\r\n\r\n"
            ),
        );
        assert_eq!(s, 200, "{b}");
        assert!(head.contains("text/html"));
        assert!(b.contains("Forge CI Verifier History"));
        assert!(b.contains("44444444-4444-4444-8444-444444444444"));

        for bad_q in ["limit=abc", "status=bogus", "extra=1"] {
            let (s, _, _) = send_raw(
                p,
                &format!(
                    "GET /v1/history?{bad_q} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nConnection: close\r\n\r\n"
                ),
            );
            assert_eq!(s, 400, "expected 400 for query {bad_q}");
        }

        let plan_body = r#"{"scope":"branch"}"#;
        let (s, _, b) = send_raw(
            p,
            &format!(
                "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {BEARER}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ROUTE_PIPELINE_PLAN}\r\nForge-Request-Id: pp-1\r\nForge-Correlation-Id: corr-pp-1\r\nConnection: close\r\n\r\n{plan_body}",
                plan_body.len()
            ),
        );
        assert_eq!(s, 200, "{b}");
        assert!(b.contains("corr-pp-1"));

        stop.store(true, Ordering::SeqCst);
        let _ = handle.join();
        engine.stop();
    }

    #[test]
    fn supervisor_engine_handles_spawn_failure_running_cancel_and_missing_logs() {
        use forge_clients::process::ProcessError;

        let fs = MemoryFsClient::new();
        let err_session = MemoryProcessSession::new();
        err_session.push_error(ProcessError::SpawnFailed {
            program: "/usr/local/libexec/forge-native-ci-check".into(),
            message: "enoent".into(),
        });
        let facade = build_facade(fs.clone(), err_session, None);
        let cfg = ServiceConfig::default_for_state_dir("/ci-sup-err", BEARER);
        let engine = SupervisorEngine::start(cfg, facade).unwrap();
        let (rec, _) = engine
            .submit(
                "55555555-5555-4555-8555-555555555555".into(),
                "main".into(),
                NATIVE_PROFILE.into(),
                None,
            )
            .unwrap();
        wait_until_terminal(&engine, rec.run_number, Duration::from_secs(5));
        let done = engine.get_by_run(rec.run_number).unwrap();
        assert_eq!(done.status, RunStatus::Failed);
        assert!(done
            .failure_reason
            .as_deref()
            .unwrap_or("")
            .contains("verifier spawn failed"));
        assert_eq!(engine.read_output(rec.run_number).unwrap(), "");
        assert!(matches!(
            engine.read_output(999),
            Err(LedgerError::NotFound(_))
        ));
        engine.stop();

        // Active run cancelled via engine.cancel() using a real /bin/sleep child
        let fs_c = MemoryFsClient::new();
        let sys_facade_c = {
            let cfg_f = FacadeConfig::empty()
                .with_fs(CoreMode::memory(fs_c.clone()))
                .with_process_session(CoreMode::production(Default::default()));
            let frozen = Registry::new()
                .register(register_clients(cfg_f).expect("register"))
                .expect("group")
                .freeze()
                .expect("freeze");
            let ((), factory) = frozen.into_factories();
            factory.create().expect("facade")
        };
        let mut cfg_c = ServiceConfig::default_for_state_dir("/ci-sup-cancel", BEARER);
        cfg_c.check_command = vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()];
        let engine_c = SupervisorEngine::start(cfg_c, sys_facade_c).unwrap();
        let (rec_c, _) = engine_c
            .submit(
                "66666666-6666-4666-8666-666666666666".into(),
                "main".into(),
                NATIVE_PROFILE.into(),
                None,
            )
            .unwrap();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) {
            if engine_c.stats().active_run == Some(rec_c.run_number) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let (_, signaled) = engine_c.cancel(rec_c.run_number).unwrap();
        assert!(signaled);
        wait_until_terminal(&engine_c, rec_c.run_number, Duration::from_secs(5));
        let cancelled = engine_c.get_by_run(rec_c.run_number).unwrap();
        assert_eq!(cancelled.status, RunStatus::Cancelled);
        assert_eq!(
            cancelled.failure_reason.as_deref(),
            Some("cancelled_while_running")
        );
        if let Some(rel) = &cancelled.log_file {
            let full = PathBuf::from("/ci-sup-cancel").join(rel);
            let _ = FsService::from_io(fs_c).execute(forge_clients::fs::FsRequest::RemoveFile(full));
            assert_eq!(engine_c.read_output(rec_c.run_number).unwrap(), "");
        }
        engine_c.stop();

        // Timeout while running (timeout_seconds = 1)
        let sys_facade_to = {
            let cfg_f = FacadeConfig::empty()
                .with_fs(CoreMode::memory(MemoryFsClient::new()))
                .with_process_session(CoreMode::production(Default::default()));
            let frozen = Registry::new()
                .register(register_clients(cfg_f).expect("register"))
                .expect("group")
                .freeze()
                .expect("freeze");
            let ((), factory) = frozen.into_factories();
            factory.create().expect("facade")
        };
        let mut cfg_to = ServiceConfig::default_for_state_dir("/ci-sup-timeout", BEARER);
        cfg_to.check_command = vec!["/bin/sh".into(), "-c".into(), "sleep 30".into()];
        cfg_to.timeout_seconds = 1;
        let engine_to = SupervisorEngine::start(cfg_to, sys_facade_to).unwrap();
        let (rec_to, _) = engine_to
            .submit(
                "77777777-7777-4777-8777-777777777777".into(),
                "main".into(),
                NATIVE_PROFILE.into(),
                None,
            )
            .unwrap();
        wait_until_terminal(&engine_to, rec_to.run_number, Duration::from_secs(5));
        let timed = engine_to.get_by_run(rec_to.run_number).unwrap();
        assert_eq!(timed.status, RunStatus::TimedOut);
        assert_eq!(timed.failure_reason.as_deref(), Some("verifier_timeout"));
        engine_to.stop();

        let bridge = build_bridge(Arc::clone(&engine_to)).unwrap();
        let cancel_route = RouteKey::new(ROUTE_CANCEL, CONTRACT_VERSION).unwrap();
        assert!(matches!(
            bridge.dispatch(
                Envelope::new(
                    Header::new(cancel_route, "c-miss").unwrap(),
                    CiServicePayload::Cancel(RunLookupArgs {
                        run_number: Some(999),
                        action_id: None,
                    }),
                ),
                &VerifiedCallerContext::authenticated(),
            ),
            Err(DispatchError::Handler(CiServiceError::NotFound(_)))
        ));
    }
}
