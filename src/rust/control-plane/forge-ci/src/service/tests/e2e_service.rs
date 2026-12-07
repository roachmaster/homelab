//! Independent public-consumer E2E, failure, restart, history, and shadow proofs
//! for `forge-ci-service`.

use forge_ci::service::boot::register;
use forge_ci::service::config::ServiceConfig;
use forge_ci::service::manifest::build_manifest_contract;
use forge_ci_common::native_policy::NATIVE_PROFILE;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::FsConfig;
use forge_clients::process::ProcessSessionConfig;
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::Factory;
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn write_script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn start_real_service(
    state_dir: &Path,
    results_root: &Path,
    script: &Path,
    token: &str,
) -> forge_ci::service::RunningCiService {
    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Production(FsConfig::default()))
        .with_process_session(CoreMode::Production(ProcessSessionConfig));

    let mut cfg = ServiceConfig::default_for_state_dir(state_dir, token);
    cfg.bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    cfg.results_root = results_root.to_path_buf();
    cfg.check_command = vec![script.to_string_lossy().into_owned()];
    cfg.timeout_seconds = 10;
    cfg.shutdown_grace_seconds = 1;

    let frozen = Registry::new()
        .register(register_clients(facade_cfg).unwrap())
        .unwrap()
        .register(register(cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), recipe) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    recipe.bind(facade).create().unwrap()
}

fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&[u8]>,
) -> (u16, String, Value) {
    let mut stream = TcpStream::connect(addr).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(bytes) = body {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", bytes.len()));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    if let Some(bytes) = body {
        stream.write_all(bytes).unwrap();
    }
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, raw_body) = text.split_once("\r\n\r\n").unwrap();
    let status = head
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let val = serde_json::from_str(raw_body).unwrap_or_else(|_| Value::String(raw_body.into()));
    (status, head.to_string(), val)
}

fn dispatch(
    addr: SocketAddr,
    token: &str,
    destination: &str,
    req_id: &str,
    payload: &Value,
) -> (u16, Value) {
    let bytes = serde_json::to_vec(payload).unwrap();
    let auth = format!("Bearer {token}");
    let (status, _, val) = http_request(
        addr,
        "POST",
        "/forge/v1/dispatch",
        &[
            ("Authorization", &auth),
            ("Forge-Envelope-Version", "1"),
            ("Forge-Contract-Version", "1"),
            ("Forge-Destination", destination),
            ("Forge-Request-Id", req_id),
        ],
        Some(&bytes),
    );
    (status, val)
}

fn poll_terminal_via_api(addr: SocketAddr, token: &str, run_number: u64) -> Value {
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        let (st, val) = dispatch(
            addr,
            token,
            "ci.verifier.status",
            &format!("poll-{run_number}"),
            &json!({ "run_number": run_number }),
        );
        assert_eq!(st, 200);
        let status = val["payload"]["run"]["status"].as_str().unwrap_or("");
        if status != "queued" && status != "running" {
            return val;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for run #{run_number}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn boot_requires_fs_and_process_streaming_and_rejects_duplicates() {
    let cfg = ServiceConfig::default_for_state_dir(
        "/var/lib/forge-ci-service",
        "token-secret-0123456789",
    );
    let partial = register_clients(FacadeConfig::empty()).unwrap();
    let err = Registry::new()
        .register(partial)
        .unwrap()
        .register(register(cfg.clone()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing fs / process-streaming must fail freeze");
    assert!(matches!(
        err.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let full = register_clients(FacadeConfig::empty()).unwrap();
    let _ = forge_ci::service::boot::SERVICE_BINDING;
    let _ = forge_ci::service::boot::GROUP_ID;
    drop(full);

    let dup_err = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap()
        .register(register(cfg).unwrap())
        .expect_err("duplicate service binding registration must fail");
    assert!(matches!(
        dup_err.reason(),
        RegistrationError::DuplicateGroup(_) | RegistrationError::BindingConflict { .. }
    ));
}

#[test]
fn e2e_submit_execute_verdict_fail_closed_history_and_shadow_parity() {
    let tmp = TempDir::new("forge-ci-svc-e2e");
    let state_dir = tmp.path().join("state");
    let results_root = tmp.path().join("results");
    fs::create_dir_all(&state_dir).unwrap();
    fs::create_dir_all(&results_root).unwrap();

    // Real helper script that inspects FORGE_GATE_MANIFEST_SHA256 and supports pass/fail + bad receipt.
    let script = tmp.path().join("fake-native-ci-check.sh");
    write_script(
        &script,
        r#"#!/bin/sh
set -eu
ACTION_ID="$1"
echo "verifier-start action=$ACTION_ID manifest=$FORGE_GATE_MANIFEST_SHA256"
if [ "$ACTION_ID" = "00000000-0000-4000-8000-000000000002" ]; then
  echo "deliberate failure" >&2
  exit 3
fi
exit 0
"#,
    );

    let token = "e2e-loopback-token-0123456789";
    let mut svc = start_real_service(&state_dir, &results_root, &script, token);
    let addr = svc.bound_addr();
    assert!(addr.ip().is_loopback());

    fs::write(
        results_root.join("00000000-0000-4000-8000-000000000001.json"),
        br#"{"action_id":"00000000-0000-4000-8000-000000000001","status":"passed","cleanup_confirmed":true}"#,
    )
    .unwrap();

    // 1. Literal string in place of gate_manifest_sha256 is rejected with 400!
    let (st_lit, err_lit) = dispatch(
        addr,
        token,
        "ci.verifier.submit",
        "req-lit",
        &json!({
            "action_id": "00000000-0000-4000-8000-000000000001",
            "branch_scope": "branch/feature-agy",
            "verification_profile": NATIVE_PROFILE,
            "gate_manifest_sha256": "forge-sdlc-jenkins-v4:branch/feature-agy"
        }),
    );
    assert_eq!(
        st_lit, 400,
        "expected 400 for literal manifest string: {err_lit}"
    );

    // 2. Real SHA-256 contract submission -> queues -> executes -> passes.
    let contract = build_manifest_contract(NATIVE_PROFILE, "branch/feature-agy").unwrap();
    let (st_sub, sub_val) = dispatch(
        addr,
        token,
        "ci.verifier.submit",
        "req-1",
        &json!({
            "action_id": "00000000-0000-4000-8000-000000000001",
            "branch_scope": "branch/feature-agy",
            "verification_profile": NATIVE_PROFILE,
            "gate_manifest_sha256": contract.gate_manifest_sha256
        }),
    );
    assert_eq!(st_sub, 202);
    assert_eq!(sub_val["payload"]["run"]["run_number"], 1);

    let done1 = poll_terminal_via_api(addr, token, 1);
    assert_eq!(done1["payload"]["run"]["status"], "passed");
    assert_eq!(done1["payload"]["run"]["verdict"], "passed");
    assert_eq!(done1["payload"]["run"]["cleanup_confirmed"], true);

    let (st_res1, res1) = dispatch(
        addr,
        token,
        "ci.verifier.result",
        "res-1",
        &json!({ "run_number": 1, "include_output": true }),
    );
    assert_eq!(st_res1, 200);
    let out1 = res1["payload"]["output"].as_str().unwrap();
    assert!(out1.contains(&contract.gate_manifest_sha256));

    // 3. Proof it can fail: deliberate non-zero exit reports RED ("failed").
    let (st_fail, _) = dispatch(
        addr,
        token,
        "ci.verifier.submit",
        "req-2",
        &json!({
            "action_id": "00000000-0000-4000-8000-000000000002",
            "branch_scope": "branch/feature-agy",
            "verification_profile": NATIVE_PROFILE
        }),
    );
    assert_eq!(st_fail, 202);
    let done2 = poll_terminal_via_api(addr, token, 2);
    assert_eq!(done2["payload"]["run"]["status"], "failed");
    assert_eq!(done2["payload"]["run"]["verdict"], "failed");
    assert_eq!(done2["payload"]["run"]["exit_code"], 3);

    // 4. Shadow comparison parity check (matched on #1 against Jenkins SUCCESS + cleanup_confirmed).
    let (st_sh, sh_val) = dispatch(
        addr,
        token,
        "ci.verifier.shadow_compare",
        "sh-1",
        &json!({
            "run_number": 1,
            "jenkins": {
                "build_number": 108,
                "result": "SUCCESS",
                "cleanup_confirmed": true,
                "branch_scope": "branch/feature-agy"
            }
        }),
    );
    assert_eq!(st_sh, 200);
    assert_eq!(sh_val["payload"]["run"]["shadow"]["state"], "matched");

    // 4b. Fail-closed receipt check over HTTP: exit 0 with cleanup_confirmed=false => failed.
    fs::write(
        results_root.join("00000000-0000-4000-8000-000000000003.json"),
        br#"{"action_id":"00000000-0000-4000-8000-000000000003","status":"passed","cleanup_confirmed":false}"#,
    )
    .unwrap();
    let (st_unconf, _) = dispatch(
        addr,
        token,
        "ci.verifier.submit",
        "req-3",
        &json!({
            "action_id": "00000000-0000-4000-8000-000000000003",
            "branch_scope": "branch/feature-agy",
            "verification_profile": NATIVE_PROFILE
        }),
    );
    assert_eq!(st_unconf, 202);
    let done3 = poll_terminal_via_api(addr, token, 3);
    assert_eq!(done3["payload"]["run"]["status"], "failed");
    assert_eq!(done3["payload"]["run"]["verdict"], "failed");
    assert_eq!(done3["payload"]["run"]["cleanup_confirmed"], false);
    assert_eq!(
        done3["payload"]["run"]["failure_reason"],
        "receipt_cleanup_unconfirmed"
    );

    // 5. Read-only GET /v1/history returns JSON & HTML views with all runs.
    let auth = format!("Bearer {token}");
    let (st_hist, _, hist_json) = http_request(
        addr,
        "GET",
        "/v1/history?limit=10",
        &[("Authorization", &auth)],
        None,
    );
    assert_eq!(st_hist, 200);
    assert_eq!(hist_json["runs"].as_array().unwrap().len(), 3);
    assert_eq!(hist_json["runs"][0]["run_number"], 3);
    assert_eq!(hist_json["runs"][1]["run_number"], 2);
    assert_eq!(hist_json["runs"][2]["run_number"], 1);

    let (st_html, head_html, _) = http_request(
        addr,
        "GET",
        "/v1/history",
        &[("Authorization", &auth), ("Accept", "text/html")],
        None,
    );
    assert_eq!(st_html, 200);
    assert!(head_html.contains("text/html"));

    svc.stop();
}

#[test]
fn restart_mid_queue_preserves_pending_fifo_and_never_reuses_run_numbers() {
    let tmp = TempDir::new("forge-ci-svc-restart");
    let state_dir = tmp.path().join("state");
    let results_root = tmp.path().join("results");
    fs::create_dir_all(&state_dir).unwrap();
    fs::create_dir_all(&results_root).unwrap();
    let marker = tmp.path().join("run1-started");
    let order_log = tmp.path().join("order.log");

    for aid in [
        "00000000-0000-4000-8000-000000000102",
        "00000000-0000-4000-8000-000000000103",
        "00000000-0000-4000-8000-000000000104",
    ] {
        fs::write(
            results_root.join(format!("{aid}.json")),
            format!(r#"{{"action_id":"{aid}","status":"passed","cleanup_confirmed":true}}"#),
        )
        .unwrap();
    }

    // Helper script sleeps on action #1 so #2 and #3 sit durably in the FIFO queue while #1 runs.
    let script = tmp.path().join("restart-check.sh");
    write_script(
        &script,
        &format!(
            "#!/bin/sh\necho \"$1\" >> \"{}\"\nif [ \"$1\" = \"00000000-0000-4000-8000-000000000101\" ]; then\n  touch \"{}\"\n  sleep 30\nfi\nexit 0\n",
            order_log.display(),
            marker.display(),
        ),
    );

    let token = "restart-proof-token-0123456789";
    let mut svc1 = start_real_service(&state_dir, &results_root, &script, token);
    let addr1 = svc1.bound_addr();

    for (idx, aid) in [
        "00000000-0000-4000-8000-000000000101",
        "00000000-0000-4000-8000-000000000102",
        "00000000-0000-4000-8000-000000000103",
    ]
    .iter()
    .enumerate()
    {
        let (st, val) = dispatch(
            addr1,
            token,
            "ci.verifier.submit",
            &format!("sub-{}", idx + 1),
            &json!({
                "action_id": aid,
                "branch_scope": "branch/feature-agy",
                "verification_profile": NATIVE_PROFILE,
            }),
        );
        assert_eq!(st, 202);
        assert_eq!(val["payload"]["run"]["run_number"], (idx + 1) as u64);
    }

    // Wait until run #1 has actually started inside the single execution slot.
    let start_wait = Instant::now() + Duration::from_secs(5);
    while !marker.exists() {
        assert!(Instant::now() < start_wait, "run #1 never started");
        thread::sleep(Duration::from_millis(15));
    }

    // Stop mid-queue! Run #1 is interrupted; runs #2 and #3 remain queued on disk.
    svc1.stop();
    drop(svc1);

    // Restart a fresh microservice instance pointing at the same durable state_dir.
    let mut svc2 = start_real_service(&state_dir, &results_root, &script, token);
    let addr2 = svc2.bound_addr();

    let d1 = poll_terminal_via_api(addr2, token, 1);
    let d2 = poll_terminal_via_api(addr2, token, 2);
    let d3 = poll_terminal_via_api(addr2, token, 3);

    assert_eq!(d1["payload"]["run"]["status"], "interrupted");
    assert_eq!(d1["payload"]["run"]["verdict"], "failed");
    assert_eq!(d2["payload"]["run"]["status"], "passed");
    assert_eq!(d2["payload"]["run"]["run_number"], 2);
    assert_eq!(d3["payload"]["run"]["status"], "passed");
    assert_eq!(d3["payload"]["run"]["run_number"], 3);

    // Next submission gets #4 (never reuses #1..#3).
    let (st4, val4) = dispatch(
        addr2,
        token,
        "ci.verifier.submit",
        "sub-4",
        &json!({
            "action_id": "00000000-0000-4000-8000-000000000104",
            "branch_scope": "main",
            "verification_profile": NATIVE_PROFILE,
        }),
    );
    assert_eq!(st4, 202);
    assert_eq!(val4["payload"]["run"]["run_number"], 4);
    let d4 = poll_terminal_via_api(addr2, token, 4);
    assert_eq!(d4["payload"]["run"]["status"], "passed");

    let recorded = fs::read_to_string(&order_log).unwrap();
    let lines: Vec<&str> = recorded.lines().collect();
    assert_eq!(
        lines,
        vec![
            "00000000-0000-4000-8000-000000000101",
            "00000000-0000-4000-8000-000000000102",
            "00000000-0000-4000-8000-000000000103",
            "00000000-0000-4000-8000-000000000104",
        ]
    );
    svc2.stop();
}
