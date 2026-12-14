//! Loopback HTTP front-door and bounded `ProcessOps` launcher tests for
//! `guardian.rc_smoke.run@1` (Order-3 verification for `rc` and `main` precheck).

use super::super::{
    find, load_branch_guardian_token, serve, CliRcSmokeJobLauncher, RcSmokeIngress, Services,
    CANONICAL_DISPATCH,
};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::ProcessService;
use forge_core::io_client::IoClient;
use forge_work::branch_guardian::suite_runner::{
    RcSmokeDispatchConfig, RcSmokeJobOrder, SuiteOutcome, RC_SMOKE_RUN_DESTINATION,
    RC_SMOKE_RUN_KIND,
};
use forge_work::branch_guardian::Revision;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const OP_TOKEN: &str = "11111111111111111111111111111111";
const GUARDIAN_TOKEN: &str = "55555555555555555555555555555555";

fn send_post(port: u16, token: &str, req_id: &str, body: &Value) -> (u16, Value) {
    let payload = body.to_string();
    let req = format!(
        "POST {CANONICAL_DISPATCH} HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Forge-Envelope-Version: 1\r\n\
         Forge-Contract-Version: 1\r\n\
         Forge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\n\
         Forge-Request-Id: {req_id}\r\n\
         Connection: close\r\n\r\n\
         {payload}",
        payload.len()
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let sep = find(&buf, b"\r\n\r\n").expect("HTTP separator");
    let status: u16 = std::str::from_utf8(&buf[..sep])
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let parsed: Value = serde_json::from_slice(&buf[sep + 4..]).unwrap();
    (status, parsed)
}

#[test]
fn cli_rc_smoke_launcher_passes_full_40_hex_commit_and_hashes_failure_logs() {
    let mem = MemoryProcessClient::new();
    // 1. Pass path: helm upgrade --install + kubectl wait succeed.
    mem.push_exit(0, b"Release installed\n".to_vec(), Vec::new());
    mem.push_exit(
        0,
        b"job.batch/forge-rc-smoke-rc-aaaaaaaaaaaa condition met\n".to_vec(),
        Vec::new(),
    );
    // 2. Fail path: helm succeeds, kubectl wait fails, kubectl logs returns failure output.
    mem.push_exit(0, b"Release installed\n".to_vec(), Vec::new());
    mem.push_exit(1, Vec::new(), b"timed out waiting for job\n".to_vec());
    mem.push_exit(0, b"FAILED rc_external_sql_and_saga\n".to_vec(), Vec::new());

    let launcher = CliRcSmokeJobLauncher::new(
        Arc::new(ProcessService::from_io(mem.clone())),
        "/opt/homelab-forge/charts/forge-rc-smoke",
        None,
    );
    let cand = Revision {
        oid: "a".repeat(40),
        tree: "1".repeat(40),
    };
    let rc_order =
        RcSmokeDispatchConfig::for_rc("/var/lib/forge/rc", "rc-smoke-mission-control", None)
            .build_order(&cand)
            .unwrap();
    assert_eq!(launcher.execute(rc_order).unwrap(), SuiteOutcome::Pass);

    let precheck_order = RcSmokeDispatchConfig::for_main_precheck(
        "/var/lib/forge/precheck",
        "rc-smoke-mission-control",
        None,
    )
    .build_order(&cand)
    .unwrap();
    let fail = launcher.execute(precheck_order).unwrap();
    match fail {
        SuiteOutcome::Fail {
            repro_target,
            summary,
            artifact_sha256,
        } => {
            assert_eq!(repro_target, "rc-smoke");
            assert!(summary.contains("FAILED rc_external_sql_and_saga"));
            assert_eq!(artifact_sha256.len(), 64);
        }
        SuiteOutcome::Pass => panic!("expected Fail outcome"),
    }

    let calls = mem.recorded_requests();
    assert_eq!(calls.len(), 5);
    assert!(calls[0]
        .argv
        .iter()
        .any(|arg| arg == &format!("sourceCommit={}", "a".repeat(40))));
    assert!(calls[2]
        .argv
        .iter()
        .any(|arg| arg == &format!("sourceCommit={}", "a".repeat(40))));
    assert!(calls[2].argv.iter().any(|arg| arg.contains("precheck")));

    // Short commit is rejected before invoking any subprocess.
    let bad_order = RcSmokeJobOrder {
        release_name: "forge-rc-smoke-rc-short".into(),
        namespace: "cicd".into(),
        source_commit: "abc123".into(),
        candidate_tree: "1".repeat(40),
        source_path: "/var/lib/forge/rc".into(),
        owner_id: "rc-smoke-mission-control".into(),
        smoke_binary_path: None,
        tier_label: "rc".into(),
    };
    assert!(launcher.execute(bad_order).is_err());
    assert_eq!(mem.recorded_requests().len(), 5);
}

#[test]
fn guardian_rc_smoke_front_door_enforces_scoped_token_and_dispatches_orders() {
    let dir = std::env::temp_dir().join(format!("forge-guardian-tok-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut env = HashMap::new();
    env.insert("CREDENTIALS_DIRECTORY".into(), dir.display().to_string());
    std::fs::write(dir.join("branch-guardian.token"), OP_TOKEN).unwrap();
    assert!(load_branch_guardian_token(&env, &[Some(OP_TOKEN)]).is_err());
    std::fs::write(
        dir.join("branch-guardian.token"),
        format!("{GUARDIAN_TOKEN}\n"),
    )
    .unwrap();
    assert_eq!(
        load_branch_guardian_token(&env, &[Some(OP_TOKEN)])
            .unwrap()
            .as_deref(),
        Some(GUARDIAN_TOKEN)
    );
    let _ = std::fs::remove_dir_all(&dir);

    let mem = MemoryProcessClient::new();
    mem.push_exit(0, b"installed\n".to_vec(), Vec::new());
    mem.push_exit(0, b"complete\n".to_vec(), Vec::new());
    let launcher = Arc::new(CliRcSmokeJobLauncher::new(
        Arc::new(ProcessService::from_io(mem)),
        "/opt/homelab-forge/charts/forge-rc-smoke",
        None,
    ));
    let mut workspace = forge_postgres::PgConfig::new("mission-control");
    workspace.host = "/nonexistent/runner-rc-smoke-test".into();
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: None,
        defect_dlq: None,
        rc_smoke: Some(RcSmokeIngress::new(launcher, GUARDIAN_TOKEN.into())),
        workspace,
        work: None,
        usage: None,
        drive_packets: None,
    });

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let srv_stop = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        serve(
            listener,
            services,
            Arc::new(OP_TOKEN.into()),
            Arc::new(AtomicBool::new(true)),
            srv_stop,
        );
    });

    let order =
        RcSmokeDispatchConfig::for_rc("/var/lib/forge/rc", "rc-smoke-mission-control", None)
            .build_order(&Revision {
                oid: "b".repeat(40),
                tree: "2".repeat(40),
            })
            .unwrap();
    let body = json!({
        "kind": RC_SMOKE_RUN_KIND,
        "order": order,
    });

    // Operator token cannot invoke guardian.rc_smoke.run.
    let (denied_status, _) = send_post(port, OP_TOKEN, "req-deny", &body);
    assert_eq!(denied_status, 403);

    // Scoped branch-guardian token succeeds through rc_smoke_bridge().
    let (ok_status, resp) = send_post(port, GUARDIAN_TOKEN, "req-ok", &body);
    assert_eq!(ok_status, 200, "{resp}");
    assert_eq!(resp["ok"], true);
    assert_eq!(resp["outcome"]["status"], "pass");

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
}

fn send_raw_http(port: u16, raw: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let sep = find(&buf, b"\r\n\r\n").expect("HTTP separator");
    let status: u16 = std::str::from_utf8(&buf[..sep])
        .unwrap()
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let parsed: Value = serde_json::from_slice(&buf[sep + 4..]).unwrap();
    (status, parsed)
}

#[test]
fn q17_slice4_rc_smoke_rejects_malformed_dispatches_and_launcher_errors() {
    use forge_work::branch_guardian::GuardianError;

    // 1. Launcher error branches: kubeconfig + smoke_binary_path, helm failure, empty failure logs
    let mem = MemoryProcessClient::new();
    // Helm failure -> GuardianError::Port
    mem.push_exit(1, Vec::new(), b"helm failed".to_vec());
    // Helm ok, wait fails with empty stderr, logs empty -> fallback summary
    mem.push_exit(0, Vec::new(), Vec::new());
    mem.push_exit(1, Vec::new(), Vec::new());
    mem.push_exit(0, Vec::new(), Vec::new());
    // Helm ok, wait fails with whitespace stderr, logs whitespace -> fallback summary
    mem.push_exit(0, Vec::new(), Vec::new());
    mem.push_exit(1, Vec::new(), b"   \n".to_vec());
    mem.push_exit(0, b"  \t ".to_vec(), Vec::new());

    let launcher = CliRcSmokeJobLauncher::new(
        Arc::new(ProcessService::from_io(mem.clone())),
        "/opt/homelab-forge/charts/forge-rc-smoke",
        Some(std::path::PathBuf::from("/etc/rancher/k3s/k3s.yaml")),
    );
    let cand = Revision {
        oid: "c".repeat(40),
        tree: "3".repeat(40),
    };
    let order_with_bin = RcSmokeDispatchConfig::for_rc(
        "/var/lib/forge/rc",
        "rc-smoke-mission-control",
        Some("/usr/local/bin/forge-rc-smoke".into()),
    )
    .build_order(&cand)
    .unwrap();
    assert_eq!(launcher.execute(order_with_bin.clone()), Err(GuardianError::Port));

    let empty_fail = launcher.execute(order_with_bin.clone()).unwrap();
    assert!(matches!(
        empty_fail,
        SuiteOutcome::Fail { ref summary, .. } if summary.contains("without log output")
    ));

    let ws_fail = launcher.execute(order_with_bin.clone()).unwrap();
    assert!(matches!(
        ws_fail,
        SuiteOutcome::Fail { ref summary, .. } if summary.contains("forge-rc-smoke failed for")
    ));

    // 2. Front-door HTTP error paths via dispatch_rc_smoke
    let mem2 = MemoryProcessClient::new();
    // Make launcher return Err(GuardianError::Port) for the 503 test
    mem2.push_exit(1, Vec::new(), b"helm err".to_vec());
    let failing_launcher = Arc::new(CliRcSmokeJobLauncher::new(
        Arc::new(ProcessService::from_io(mem2)),
        "/opt/homelab-forge/charts/forge-rc-smoke",
        None,
    ));
    let mut workspace = forge_postgres::PgConfig::new("mission-control");
    workspace.host = "/nonexistent/runner-rc-smoke-s4".into();
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: None,
        defect_dlq: None,
        rc_smoke: Some(RcSmokeIngress::new(failing_launcher, GUARDIAN_TOKEN.into())),
        workspace,
        work: None,
        usage: None,
        drive_packets: None,
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let srv_stop = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        serve(
            listener,
            services,
            Arc::new(OP_TOKEN.into()),
            Arc::new(AtomicBool::new(true)),
            srv_stop,
        );
    });

    // Wrong path -> 404 (must carry RC_SMOKE_RUN_DESTINATION to enter dispatch_rc_smoke)
    let (s, b) = send_raw_http(
        port,
        &format!(
            "POST /wrong HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {GUARDIAN_TOKEN}\r\nForge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\nForge-Request-Id: r1\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(s, 404, "{b}");
    // Wrong method -> 405
    let (s, b) = send_raw_http(
        port,
        &format!(
            "GET {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {GUARDIAN_TOKEN}\r\nForge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\nForge-Request-Id: r2\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(s, 405, "{b}");
    // Missing Forge-Request-Id -> 400
    let (s, b) = send_raw_http(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {GUARDIAN_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");
    // Missing Forge-Envelope-Version -> 400
    let (s, b) = send_raw_http(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {GUARDIAN_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\nForge-Request-Id: r3\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");
    // Duplicate destination -> 400
    let (s, b) = send_raw_http(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {GUARDIAN_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\nForge-Destination: wrong.dest\r\nForge-Request-Id: r4\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");
    // Bad Content-Type -> 400
    let (s, b) = send_raw_http(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {GUARDIAN_TOKEN}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\nForge-Request-Id: r5\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");
    // Invalid JSON -> 400
    let (s, b) = send_raw_http(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {GUARDIAN_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {RC_SMOKE_RUN_DESTINATION}\r\nForge-Request-Id: r6\r\nConnection: close\r\n\r\n{{{{"
        ),
    );
    assert_eq!(s, 400, "{b}");
    // Wrong kind -> 400
    let (s, b) = send_post(port, GUARDIAN_TOKEN, "r7", &json!({"kind": "wrong"}));
    assert_eq!(s, 400, "{b}");
    // Missing order -> 400
    let (s, b) = send_post(port, GUARDIAN_TOKEN, "r8", &json!({"kind": RC_SMOKE_RUN_KIND}));
    assert_eq!(s, 400, "{b}");
    // Malformed order -> 400
    let (s, b) = send_post(
        port,
        GUARDIAN_TOKEN,
        "r9",
        &json!({"kind": RC_SMOKE_RUN_KIND, "order": {"bad": true}}),
    );
    assert_eq!(s, 400, "{b}");
    // Contract-invalid order (short commit) -> 400
    let mut bad_order = order_with_bin.clone();
    bad_order.source_commit = "short".into();
    let (s, b) = send_post(
        port,
        GUARDIAN_TOKEN,
        "r10",
        &json!({"kind": RC_SMOKE_RUN_KIND, "order": bad_order}),
    );
    assert_eq!(s, 400, "{b}");
    // Valid order with failing launcher -> 503
    let (s, b) = send_post(
        port,
        GUARDIAN_TOKEN,
        "r11",
        &json!({"kind": RC_SMOKE_RUN_KIND, "order": order_with_bin}),
    );
    assert_eq!(s, 503, "{b}");

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
}
