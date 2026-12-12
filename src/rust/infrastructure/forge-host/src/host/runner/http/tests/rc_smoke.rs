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
