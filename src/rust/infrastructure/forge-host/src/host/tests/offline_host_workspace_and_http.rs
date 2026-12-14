//! Offline integration coverage for `forge-host` `DaemonKind`, `BootError`, `boot::Config`
//! validation, and `runner_http` dispatch routing & error guards.

use forge_host::boot::{BootError, Config, DaemonKind};
use forge_host::runner_http::{serve_with_credentials, Services};
use forge_postgres::boot as postgres_boot;
use forge_postgres::PgConfig;
use forge_usage::boot as usage_boot;
use forge_work::boot as work_boot;
use forge_work::publication::boot as publication_boot;
use forge_work::worker::boot as worker_boot;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

fn send_http(port: u16, req: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    s.write_all(req.as_bytes()).unwrap();
    let _ = s.flush();
    let _ = s.shutdown(Shutdown::Write);
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    (status, out)
}

#[test]
fn host_daemon_kinds_and_config_validation_cover_errors() {
    for kind in [
        DaemonKind::CodingWorker,
        DaemonKind::Runner,
        DaemonKind::ExternalDelivery,
        DaemonKind::GpuWorker,
    ] {
        assert!(!kind.binding().is_empty());
        assert!(!kind.required_bindings().is_empty());
    }

    let valid = Config {
        owner: "leonardo".into(),
        postgres: postgres_boot::Config::new("leonardo"),
        work: work_boot::Config::default(),
        worker: worker_boot::Config::default(),
        publication: publication_boot::Config::default(),
        usage: usage_boot::Config::default(),
    };
    let _ = valid.validate();

    let mut empty_owner = valid;
    empty_owner.owner = "   ".into();
    let err = empty_owner.validate().unwrap_err();
    assert!(matches!(err, BootError::Configuration(_)));
    assert!(!err.to_string().is_empty());
    assert!(std::error::Error::source(&err).is_none());
}

#[test]
fn runner_http_rejects_bad_headers_methods_tokens_and_bodies() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let tok = Arc::new("a".repeat(32));
    let sub = Some(Arc::new("b".repeat(32)));
    let ctrl = Some(Arc::new("c".repeat(32)));
    let ready = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    let services = Arc::new(Services {
        workspace: PgConfig {
            host: "/run/postgresql".into(),
            port: 5432,
            dbname: "forge_agent".into(),
            user: "forge_coding_reconciler".into(),
            password: None,
            owner: "leonardo".into(),
            connect_timeout: Duration::from_secs(5),
            statement_timeout: Duration::from_secs(5),
        },
        work: None,
        usage: None,
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: None,
        defect_dlq: None,
        rc_smoke: None,
        drive_packets: None,
    });

    let srv_stop = Arc::clone(&stop);
    let srv = thread::spawn(move || {
        serve_with_credentials(listener, services, tok, sub, ctrl, ready, srv_stop);
    });

    let auth_tok = "a".repeat(32);
    let sub_tok = "b".repeat(32);
    let ctrl_tok = "c".repeat(32);

    // 404 on unknown route (authed)
    let (s, _) = send_http(
        port,
        &format!(
            "GET /missing HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {auth_tok}\r\n\r\n"
        ),
    );
    assert_eq!(s, 404);

    // Unexpected Forge-* header on /forge/v1/dispatch
    let (s, _) = send_http(
        port,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {auth_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: work.submit\r\nForge-Request-Id: r1\r\nForge-Extra: bad\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 400 || s == 404);

    // Duplicate Authorization header rejected
    let (s, _) = send_http(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {auth_tok}\r\nAuthorization: Bearer {auth_tok}\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 401);

    // Submit-only token calling disallowed destination -> 403
    let (s, _) = send_http(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {sub_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: jenkins.status\r\nForge-Request-Id: r2\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 403 || s == 401);

    // Control-only token calling allowed canonical destination vs disallowed
    let (s, _) = send_http(
        port,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {ctrl_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: ide.work.cancel\r\nForge-Request-Id: r3\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 503 || s == 403 || s == 400);
    let (s, _) = send_http(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {ctrl_tok}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: usage.summary\r\nForge-Request-Id: r4\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    );
    assert!(s == 403 || s == 401);

    stop.store(true, Ordering::SeqCst);
    let _ = srv.join();
}

fn s4_temp_dir(prefix: &str) -> std::path::PathBuf {
    use std::sync::atomic::AtomicU64;
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

fn s4_cleared_cmd(bin: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(bin);
    cmd.stdin(std::process::Stdio::null()).env_clear();
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

fn s4_pick_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn s4_send_sigterm(pid: u32) {
    let status = std::process::Command::new("/bin/kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .expect("send SIGTERM");
    assert!(status.success(), "kill -TERM {pid} failed");
}

#[test]
fn runner_requires_recovery_credentials_before_serving_scoped_ingresses() {
    let dir = s4_temp_dir("forge-runner-s4");
    std::fs::create_dir_all(&dir).unwrap();
    let creds = dir.join("creds");
    std::fs::create_dir_all(&creds).unwrap();
    let global_root = dir.join("global-release");
    let web_root = dir.join("global-release-web");
    let seq_dir = dir.join("seq");
    std::fs::create_dir_all(&global_root).unwrap();
    std::fs::create_dir_all(&web_root).unwrap();
    std::fs::create_dir_all(&seq_dir).unwrap();

    let runner_tok = "1".repeat(64);
    let submit_tok = "2".repeat(64);
    let ctrl_tok = "3".repeat(64);
    let drive_tok = "4".repeat(64);
    let rel_pub_tok = "5".repeat(64);
    let gh_obs_tok = "6".repeat(64);
    let gh_ing_tok = "7".repeat(64);
    let stager_tok = "8".repeat(64);
    let worker_tok = "9".repeat(64);
    let guardian_tok = "a".repeat(64);
    let fetch_tok = "b".repeat(64);

    std::fs::write(creds.join("runner.token"), &runner_tok).unwrap();
    std::fs::write(creds.join("task-submit.token"), &submit_tok).unwrap();
    std::fs::write(creds.join("task-control.token"), &ctrl_tok).unwrap();
    std::fs::write(creds.join("drive-packet.token"), &drive_tok).unwrap();
    std::fs::write(creds.join("release-publish.token"), &rel_pub_tok).unwrap();
    std::fs::write(creds.join("github-observer.token"), &gh_obs_tok).unwrap();
    std::fs::write(
        creds.join("github-observer.hmac"),
        b"observer-hmac-secret-0123456789",
    )
    .unwrap();
    std::fs::write(creds.join("github-ingress.token"), &gh_ing_tok).unwrap();
    std::fs::write(
        creds.join("github-ingress.hmac"),
        b"ingress-hmac-secret-0123456789ab",
    )
    .unwrap();
    std::fs::write(creds.join("service-stager.token"), &stager_tok).unwrap();
    std::fs::write(creds.join("coding-worker.token"), &worker_tok).unwrap();
    std::fs::write(creds.join("branch-guardian.token"), &guardian_tok).unwrap();
    std::fs::write(
        creds.join("mac-node-artifact-fetch.portal.token"),
        &fetch_tok,
    )
    .unwrap();

    let nats_user = dir.join("nats.user");
    let nats_pass = dir.join("nats.pass");
    let empty_secret = dir.join("nats.empty");
    std::fs::write(&nats_user, "release-publisher\n").unwrap();
    std::fs::write(&nats_pass, "release-secret-pass\n").unwrap();
    std::fs::write(&empty_secret, "   \n").unwrap();

    let runner_bin = env!("CARGO_BIN_EXE_forge-runner");

    // 1. Release build NATS env validation fails closed on missing/unreadable/empty secrets
    let missing_user = s4_cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18091")
        .env("FORGE_RUNNER_API_ONLY", "1")
        .env("CREDENTIALS_DIRECTORY", &creds)
        .env("FORGE_RELEASE_BUILD_NATS_URL", "nats://127.0.0.1:1")
        .output()
        .unwrap();
    assert!(!missing_user.status.success());

    let bad_secret = s4_cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18091")
        .env("FORGE_RUNNER_API_ONLY", "1")
        .env("CREDENTIALS_DIRECTORY", &creds)
        .env("FORGE_RELEASE_BUILD_NATS_URL", "nats://127.0.0.1:1")
        .env("FORGE_RELEASE_BUILD_NATS_USER_FILE", dir.join("missing"))
        .output()
        .unwrap();
    assert!(!bad_secret.status.success());

    let empty_sec = s4_cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18091")
        .env("FORGE_RUNNER_API_ONLY", "1")
        .env("CREDENTIALS_DIRECTORY", &creds)
        .env("FORGE_RELEASE_BUILD_NATS_URL", "nats://127.0.0.1:1")
        .env("FORGE_RELEASE_BUILD_NATS_USER_FILE", &empty_secret)
        .output()
        .unwrap();
    assert!(!empty_sec.status.success());

    let port = s4_pick_free_port();
    let mut runner = s4_cleared_cmd(runner_bin);
    runner
        .env("PGUSER", "forge_runner")
        .env("FORGE_RUNNER_PORT", port.to_string())
        .env("FORGE_RUNNER_API_ONLY", "1")
        .env("CREDENTIALS_DIRECTORY", &creds)
        .env("FORGE_RELEASE_GLOBAL_ROOT", &global_root)
        .env("FORGE_RELEASE_WEB_ROOT", &web_root)
        .env("FORGE_RC_SMOKE_CHART_DIR", &dir)
        .env("FORGE_RC_SMOKE_KUBECONFIG", dir.join("kubeconfig"))
        .env("FORGE_RELEASE_BUILD_NATS_URL", "nats://127.0.0.1:1")
        .env("FORGE_RELEASE_BUILD_NATS_USER_FILE", &nats_user)
        .env("FORGE_RELEASE_BUILD_NATS_PASSWORD_FILE", &nats_pass)
        .env("FORGE_RELEASE_BUILD_SEQUENCE_DIR", &seq_dir)
        .env("FORGE_RELEASE_BUILD_CHART_DIR", &dir)
        .env("FORGE_RELEASE_BUILD_VALUES_FILE", dir.join("values.yaml"))
        .env("FORGE_RELEASE_BUILD_KUBECONFIG", dir.join("kubeconfig"))
        .env("FORGE_RELEASE_RECOVERY_NATS_URL", "nats://127.0.0.1:1");
    let absent = runner.output().unwrap();
    assert!(!absent.status.success());
    assert!(String::from_utf8_lossy(&absent.stderr)
        .contains("cannot read the release recovery credential"));

    // Exercise authenticated startup only in the scoped broker fixture profile.
    let Some(endpoint) = std::env::var_os("FORGE_TEST_RELEASE_RECOVERY_URL") else {
        std::fs::remove_dir_all(&dir).unwrap();
        return;
    };
    let password_file = std::env::var_os("FORGE_TEST_RELEASE_RECOVERY_CREDENTIAL_FILE")
        .expect("the scoped broker fixture supplies its responder credential");
    let credential = creds.join("jetstream-release-recovery-responder.password");
    std::fs::write(&credential, b"invalid-recovery-fixture").unwrap();
    runner.env("FORGE_RELEASE_RECOVERY_NATS_URL", endpoint);
    let wrong = runner.output().unwrap();
    assert!(!wrong.status.success());
    assert!(
        String::from_utf8_lossy(&wrong.stderr).contains("release recovery authentication failed")
    );
    std::fs::copy(password_file, credential).unwrap();
    let mut child = runner
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn forge-runner");

    let mut healthy = false;
    for _ in 0..60 {
        if let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let req = format!(
                "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {runner_tok}\r\nConnection: close\r\n\r\n"
            );
            let _ = s.write_all(req.as_bytes());
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            if resp.starts_with("HTTP/1.1 200") {
                healthy = true;
                break;
            }
        }
        if child.try_wait().unwrap().is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    if !healthy {
        let _ = child.kill();
        let out = child.wait_with_output().unwrap();
        panic!(
            "forge-runner failed to serve /health on port {port}: status={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Exercise release-publish ingress route on live runner binary (invalid JSON -> 400)
    let pub_dest = forge_work::release_publication::DESTINATION;
    let (pub_status, pub_body) = send_http(
        port,
        &format!(
            "POST /forge/v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {rel_pub_tok}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {pub_dest}\r\nForge-Request-Id: req-bin-1\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(pub_status, 400, "unexpected: {pub_body}");

    s4_send_sigterm(child.id());
    let status = child.wait().expect("wait forge-runner");
    assert!(status.success(), "forge-runner SIGTERM status: {status}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn q17_slice4_agent_proxy_coding_worker_gpu_worker_and_branch_guardian_cli_contracts() {
    let dir = s4_temp_dir("forge-bins-s4");
    std::fs::create_dir_all(&dir).unwrap();

    // 1. forge-agent-proxy: invalid env fail closed + valid loop cleanly exits on SIGTERM
    let proxy_bin = env!("CARGO_BIN_EXE_forge-agent-proxy");
    assert!(!s4_cleared_cmd(proxy_bin).output().unwrap().status.success());
    assert!(!s4_cleared_cmd(proxy_bin)
        .env("FORGE_AGENT", "agy")
        .env("FORGE_ROLE", "wrong")
        .env("FORGE_AGENT_BRANCH", "feature/agy")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(proxy_bin)
        .env("FORGE_AGENT", "unknown")
        .env("FORGE_ROLE", "agent-proxy")
        .env("FORGE_AGENT_BRANCH", "feature/unknown")
        .output()
        .unwrap()
        .status
        .success());
    let proxy_child = s4_cleared_cmd(proxy_bin)
        .env("FORGE_AGENT", "agy")
        .env("FORGE_ROLE", "agent-proxy")
        .env("FORGE_AGENT_BRANCH", "feature/agy")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn forge-agent-proxy");
    thread::sleep(Duration::from_millis(200));
    s4_send_sigterm(proxy_child.id());
    let proxy_out = proxy_child.wait_with_output().expect("wait agent-proxy");
    assert!(
        proxy_out.status.success(),
        "agent-proxy stderr: {}",
        String::from_utf8_lossy(&proxy_out.stderr)
    );
    assert!(String::from_utf8_lossy(&proxy_out.stderr).contains("workspace coordinator"));

    // 2. forge-coding-worker: config errors, defect-submit env validation, jetstream env validation, and valid startup + SIGTERM
    let cw_bin = env!("CARGO_BIN_EXE_forge-coding-worker");
    assert!(!s4_cleared_cmd(cw_bin).output().unwrap().status.success());
    assert!(!s4_cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", dir.join("missing.json"))
        .output()
        .unwrap()
        .status
        .success());
    let bad_json = dir.join("bad.json");
    std::fs::write(&bad_json, "{not-json").unwrap();
    assert!(!s4_cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &bad_json)
        .output()
        .unwrap()
        .status
        .success());
    let bad_schema = dir.join("bad-schema.json");
    std::fs::write(&bad_schema, "{}").unwrap();
    assert!(!s4_cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &bad_schema)
        .output()
        .unwrap()
        .status
        .success());

    let home_dir = dir.join("home");
    let ws_root = dir.join("workspaces");
    let state_root = dir.join("state");
    let proj_root = dir.join("project");
    let bin_path = dir.join("fake-agy");
    let creds = dir.join("cw-creds");
    for d in [&home_dir, &ws_root, &state_root, &proj_root, &creds] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(&bin_path, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::write(creds.join("runner.token"), "c".repeat(64)).unwrap();

    let valid_cw = dir.join("valid-worker.json");
    std::fs::write(
        &valid_cw,
        serde_json::json!({
            "worker_id": "worker-s4",
            "owner": "mission-control",
            "database": {
                "host": dir.join("no-pg-sock").to_string_lossy(),
                "port": 5432,
                "name": "forge_agent",
                "user": "forge_coding_worker",
                "reconciler_user": "forge_coding_reconciler"
            },
            "account": {
                "user": "lrocha",
                "uid": 1000,
                "gid": 1000,
                "home": home_dir.to_string_lossy()
            },
            "workspace_root": ws_root.to_string_lossy(),
            "state_root": state_root.to_string_lossy(),
            "projects": { "homelab": proj_root.to_string_lossy() },
            "profiles": {
                "agy-primary": {
                    "backend": "antigravity",
                    "model": "gemini-3-pro",
                    "modes": ["plan", "implement"],
                    "branch": "feature/agy"
                }
            },
            "binaries": { "antigravity": bin_path.to_string_lossy() },
            "allow_implement": true
        })
        .to_string(),
    )
    .unwrap();

    assert!(!s4_cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &valid_cw)
        .env("FORGE_WORK_SUBMIT_TOKEN_FILE", creds.join("runner.token"))
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &valid_cw)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:18083")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &valid_cw)
        .env("FORGE_WORKER_JETSTREAM_URL", "nats://127.0.0.1:4222")
        .output()
        .unwrap()
        .status
        .success());
    let cw_out = s4_cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &valid_cw)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:18083")
        .env("CREDENTIALS_DIRECTORY", &creds)
        .env("FORGE_WORK_POLICY_DIGEST", "a".repeat(64))
        .output()
        .expect("run forge-coding-worker");
    assert!(!cw_out.status.success());
    let cw_err = String::from_utf8_lossy(&cw_out.stderr);
    assert!(
        cw_err.contains("error connecting to server") || cw_err.contains("store error"),
        "unexpected forge-coding-worker stderr: {cw_err}"
    );

    // 3. forge-gpu-worker: missing env fail closed + valid proxy config starts and exits on SIGTERM
    let gpu_bin = env!("CARGO_BIN_EXE_forge-gpu-worker");
    assert!(!s4_cleared_cmd(gpu_bin).output().unwrap().status.success());
    let model_tok = dir.join("model.token");
    let proxy_tok = dir.join("proxy.token");
    std::fs::write(&model_tok, "d".repeat(64)).unwrap();
    std::fs::write(&proxy_tok, "e".repeat(64)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&model_tok, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&proxy_tok, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let mut gpu_child = s4_cleared_cmd(gpu_bin)
        .env("FORGE_WORKER_MODEL_TOKEN_FILE", &model_tok)
        .env("FORGE_WORKER_MODEL_PORT", "18089")
        .env("FORGE_PG_PROXY_URL", "http://127.0.0.1:1")
        .env("FORGE_PG_PROXY_TOKEN_FILE", &proxy_tok)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn forge-gpu-worker");
    thread::sleep(Duration::from_millis(250));
    s4_send_sigterm(gpu_child.id());
    let gpu_status = gpu_child.wait().expect("wait forge-gpu-worker");
    assert!(
        gpu_status.success(),
        "forge-gpu-worker status: {gpu_status}"
    );

    // 4. forge-branch-guardian: --help succeeds, missing role/envs/secrets fail closed
    let bg_bin = env!("CARGO_BIN_EXE_forge-branch-guardian");
    let bg_help = s4_cleared_cmd(bg_bin).arg("--help").output().unwrap();
    assert!(bg_help.status.success());
    assert!(String::from_utf8_lossy(&bg_help.stdout).contains("forge-branch-guardian"));

    let secret_ok = dir.join("bg-secret.txt");
    let secret_empty = dir.join("bg-empty.txt");
    std::fs::write(&secret_ok, "f".repeat(40)).unwrap();
    std::fs::write(&secret_empty, "   \n").unwrap();

    assert!(!s4_cleared_cmd(bg_bin).output().unwrap().status.success());
    assert!(!s4_cleared_cmd(bg_bin)
        .env("FORGE_ROLE", "branch-guardian")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(bg_bin)
        .env("FORGE_ROLE", "branch-guardian")
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &secret_ok)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(bg_bin)
        .env("FORGE_ROLE", "branch-guardian")
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &secret_ok)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:18083")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(bg_bin)
        .env("FORGE_ROLE", "branch-guardian")
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &secret_ok)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:18083")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &secret_ok)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(bg_bin)
        .env("FORGE_ROLE", "branch-guardian")
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &secret_ok)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:18083")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &secret_ok)
        .env("FORGE_CI_DISPATCH_URL", "http://127.0.0.1:18090")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(bg_bin)
        .env("FORGE_ROLE", "branch-guardian")
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &secret_empty)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:18083")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &secret_ok)
        .env("FORGE_CI_DISPATCH_URL", "http://127.0.0.1:18090")
        .env("FORGE_CI_DISPATCH_TOKEN_FILE", &secret_ok)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!s4_cleared_cmd(bg_bin)
        .arg("--validate-config")
        .env("FORGE_ROLE", "branch-guardian")
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &secret_ok)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:18083")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &secret_ok)
        .env("FORGE_CI_DISPATCH_URL", "http://127.0.0.1:18090")
        .env("FORGE_CI_DISPATCH_TOKEN_FILE", &secret_ok)
        .output()
        .unwrap()
        .status
        .success());

    let _ = std::fs::remove_dir_all(&dir);
}
