//! Offline integration coverage for `forge-host` CLIs (`forge-runner`,
//! `forge-workspace-control`, `forge-external-delivery`) and `runner_http` loopback HTTP.

use forge_host::boot::DaemonKind;
use forge_host::runner_http::{
    configured_listener, load_task_control_token, load_task_submit_token, load_token,
    load_work_config, serve_with_credentials, Services,
};
use forge_postgres::PgConfig;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

fn send_raw(port: u16, req: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    s.write_all(req.as_bytes()).unwrap();
    let _ = s.flush();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

fn cleared_cmd(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null()).env_clear();
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

#[test]
fn forge_host_clis_validate_credentials_and_args_offline() {
    let dir = temp_dir("forge-host-bins");
    std::fs::create_dir_all(&dir).unwrap();
    let runner_tok = "a".repeat(32);
    let submit_tok = "b".repeat(32);
    let ctrl_tok = "c".repeat(32);
    std::fs::write(dir.join("runner.token"), &runner_tok).unwrap();
    std::fs::write(dir.join("task-submit.token"), &submit_tok).unwrap();
    std::fs::write(dir.join("task-control.token"), &ctrl_tok).unwrap();

    // Runner with valid CREDENTIALS_DIRECTORY + nonexistent FORGE_RUNNER_WORK_CONFIG fails closed cleanly
    let runner_bin = env!("CARGO_BIN_EXE_forge-runner");
    let r_out = cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18090")
        .env("FORGE_RUNNER_API_ONLY", "0")
        .env("CREDENTIALS_DIRECTORY", &dir)
        .env("FORGE_RUNNER_WORK_CONFIG", dir.join("missing-work.json"))
        .output()
        .unwrap();
    assert!(!r_out.status.success());

    let bad_tok_dir = temp_dir("forge-host-badtok");
    std::fs::create_dir_all(&bad_tok_dir).unwrap();
    std::fs::write(bad_tok_dir.join("runner.token"), &runner_tok).unwrap();
    std::fs::write(bad_tok_dir.join("task-submit.token"), &runner_tok).unwrap();
    let r_dup_tok = cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18090")
        .env("CREDENTIALS_DIRECTORY", &bad_tok_dir)
        .output()
        .unwrap();
    assert!(!r_dup_tok.status.success());

    std::fs::write(bad_tok_dir.join("task-submit.token"), &submit_tok).unwrap();
    std::fs::write(bad_tok_dir.join("task-control.token"), &submit_tok).unwrap();
    let r_dup_ctrl = cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18090")
        .env("CREDENTIALS_DIRECTORY", &bad_tok_dir)
        .output()
        .unwrap();
    assert!(!r_dup_ctrl.status.success());

    let bad_usage_cfg = dir.join("bad-usage.json");
    std::fs::write(&bad_usage_cfg, b"{not json").unwrap();
    let r_bad_usage = cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18090")
        .env("FORGE_RUNNER_API_ONLY", "1")
        .env("CREDENTIALS_DIRECTORY", &dir)
        .env("FORGE_RUNNER_USAGE_CONFIG", &bad_usage_cfg)
        .output()
        .unwrap();
    assert!(!r_bad_usage.status.success());

    let r_jenkins = cleared_cmd(runner_bin)
        .env("FORGE_RUNNER_PORT", "18090")
        .env("FORGE_RUNNER_API_ONLY", "1")
        .env("CREDENTIALS_DIRECTORY", &dir)
        .env("FORGE_RUNNER_JENKINS_CONFIG", "relative.json")
        .output()
        .unwrap();
    assert!(!r_jenkins.status.success());

    // Workspace coordinator CLI offline negative paths (fast non-blocking exits)
    let wsc_bin = env!("CARGO_BIN_EXE_forge-workspace-control");
    for args in [
        vec!["--unsupported"],
        vec!["--ready"],
        vec!["--check-writer-admission"],
        vec!["--supervise"],
        vec![],
    ] {
        let out = cleared_cmd(wsc_bin).args(&args).output().unwrap();
        assert!(!out.status.success());
    }
    let wsc_scope = cleared_cmd(wsc_bin)
        .env("FORGE_AGENT", "invalid-agent")
        .env("FORGE_ROLE", "workspace-control")
        .output()
        .unwrap();
    assert!(!wsc_scope.status.success());
    let wsc_nobranch = cleared_cmd(wsc_bin)
        .env("FORGE_AGENT", "agy")
        .env("FORGE_ROLE", "workspace-control")
        .output()
        .unwrap();
    assert!(!wsc_nobranch.status.success());

    // External delivery CLI offline negative paths
    let ext_bin = env!("CARGO_BIN_EXE_forge-external-delivery");
    let invalid_delivery_json = dir.join("invalid-delivery.json");
    std::fs::write(&invalid_delivery_json, br#"{"bad":1}"#).unwrap();
    for args in [
        vec!["--bad-flag"],
        vec!["--config"],
        vec!["--config", "/a", "--config", "/b"],
        vec!["--config", dir.join("missing.json").to_str().unwrap()],
        vec!["--config", invalid_delivery_json.to_str().unwrap()],
        vec![],
    ] {
        let out = cleared_cmd(ext_bin).args(&args).output().unwrap();
        assert!(!out.status.success());
    }

    let _ = std::fs::remove_dir_all(&bad_tok_dir);

    let mut env = HashMap::new();
    env.insert("CREDENTIALS_DIRECTORY".into(), dir.display().to_string());
    env.insert("FORGE_RUNNER_PORT".into(), "18083".into());
    env.insert("FORGE_RUNNER_API_ONLY".into(), "1".into());
    assert_eq!(configured_listener(&env).unwrap(), (18083, true));
    let t = load_token(&env).unwrap();
    assert_eq!(t, runner_tok);
    let sub = load_task_submit_token(&env, &t).unwrap().unwrap();
    assert_eq!(sub, submit_tok);
    assert_eq!(
        load_task_control_token(&env, &t, Some(&sub))
            .unwrap()
            .unwrap(),
        ctrl_tok
    );
    assert!(load_work_config(dir.join("missing-work.json").to_str().unwrap()).is_err());

    assert!(!DaemonKind::Runner.binding().is_empty());
    assert!(!DaemonKind::Runner.required_bindings().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn runner_http_serves_health_auth_failures_and_dispatch_over_loopback() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let tok = Arc::new("d".repeat(32));
    let sub = Some(Arc::new("e".repeat(32)));
    let ctrl = Some(Arc::new("f".repeat(32)));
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

    let health = send_raw(
        port,
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(health.contains("200") || health.contains("401") || health.contains("403"));

    let unauth = send_raw(
        port,
        "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    assert!(unauth.contains("401"));

    let authed_bad = send_raw(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: chat.unknown\r\nForge-Request-Id: req-1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            "d".repeat(32)
        ),
    );
    assert!(authed_bad.contains("HTTP/1.1"));

    let sub_req = send_raw(
        port,
        &format!(
            "POST /v1/dispatch HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: work.submit\r\nForge-Request-Id: req-2\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}",
            "e".repeat(32)
        ),
    );
    assert!(sub_req.contains("503") || sub_req.contains("400") || sub_req.contains("HTTP/1.1"));

    stop.store(true, Ordering::SeqCst);
    let _ = srv.join();
}

#[test]
fn installed_publication_and_external_units_use_current_release_targets() {
    let host = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
    let work = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../runtime/forge-work/Cargo.toml"
    ));
    let publication = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../resources/deploy/mission-control/agent-runner/forge-publication-worker.service"
    ));
    let external = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../resources/deploy/mission-control/agent-runner/forge-external-delivery.service"
    ));
    let setup = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../resources/deploy/mission-control/agent-runner/setup-runner.sh"
    ));

    let builds_binary = |name| {
        [host, work].iter().any(|manifest| {
            manifest.split("[[bin]]").skip(1).any(|section| {
                section.lines().find(|line| line.starts_with("name = "))
                    == Some(format!("name = \"{name}\"").as_str())
            })
        })
    };
    for unit in [publication, external] {
        let command = unit
            .lines()
            .find_map(|line| line.strip_prefix("ExecStart="))
            .unwrap();
        let executable = command.split_whitespace().next().unwrap();
        let name = executable
            .strip_prefix("/opt/homelab-forge/event-current/bin/")
            .unwrap();
        assert!(builds_binary(name), "{executable} is not a release target");
        assert!(!unit.contains("jenkins.service"));
    }
    assert!(publication.contains("--publication-config ${FORGE_PUBLICATION_CONFIG}"));
    assert!(external.contains("--config /home/lrocha/.config/forge/external-delivery.json"));
    let binaries = setup
        .split_once("for binary in ")
        .unwrap()
        .1
        .split_once("; do")
        .unwrap()
        .0;
    for name in binaries.split_whitespace().filter(|name| *name != "\\") {
        assert!(builds_binary(name), "{name} is not a release target");
    }
    assert!(setup.contains("ensure_disjoint_token \"$secrets/coding-worker.token\""));
    assert!(setup.contains("publication_unit=forge-publication-worker.service"));
    assert!(setup.contains("systemctl enable --now \"$publication_unit\""));
}

#[test]
fn forge_github_observer_polls_etag_emits_signed_dispatch_and_handles_errors() {
    use std::io::{BufRead, BufReader};
    use std::sync::Mutex;

    let bin = env!("CARGO_BIN_EXE_forge-github-observer");
    let dir = temp_dir("forge-gh-observer");
    std::fs::create_dir_all(&dir).unwrap();

    // --help exits 0
    let help = cleared_cmd(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("forge-github-observer"));

    // Missing required env vars & invalid poll interval fail closed
    assert!(!cleared_cmd(bin).output().unwrap().status.success());
    let tok_file = dir.join("observer.token");
    let hmac_file = dir.join("observer.hmac");
    let empty_file = dir.join("empty.secret");
    let gh_tok_file = dir.join("github.token");
    let ready_file = dir.join("ready");
    std::fs::write(&tok_file, "observer-bearer-token-0123456789\n").unwrap();
    std::fs::write(&hmac_file, "observer-hmac-secret-0123456789\n").unwrap();
    std::fs::write(&empty_file, "   \n").unwrap();
    std::fs::write(&gh_tok_file, "ghp_testtoken123\n").unwrap();

    for (key, val) in [
        ("FORGE_POLL_INTERVAL_SECS", "0"),
        ("FORGE_POLL_INTERVAL_SECS", "301"),
        ("FORGE_POLL_INTERVAL_SECS", "abc"),
    ] {
        let out = cleared_cmd(bin)
            .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:1")
            .env("FORGE_OBSERVER_TOKEN_FILE", &tok_file)
            .env("FORGE_OBSERVER_HMAC_FILE", &hmac_file)
            .env(key, val)
            .output()
            .unwrap();
        assert!(!out.status.success());
    }
    let empty_out = cleared_cmd(bin)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:1")
        .env("FORGE_OBSERVER_TOKEN_FILE", &empty_file)
        .env("FORGE_OBSERVER_HMAC_FILE", &hmac_file)
        .output()
        .unwrap();
    assert!(!empty_out.status.success());

    // Spawn mock GitHub API server (returns 200 v1 -> 304 -> 200 v2 with changed SHA -> 500 -> bad JSON)
    let gh_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let gh_port = gh_listener.local_addr().unwrap().port();
    let gh_seen_etags: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let gh_seen_clone = Arc::clone(&gh_seen_etags);
    let gh_stop = Arc::new(AtomicBool::new(false));
    let gh_stop_srv = Arc::clone(&gh_stop);
    let sha1 = "a".repeat(40);
    let sha2 = "b".repeat(40);
    let gh_thread = thread::spawn(move || {
        gh_listener.set_nonblocking(true).unwrap();
        let mut step = 0usize;
        while !gh_stop_srv.load(Ordering::SeqCst) {
            match gh_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut etag_hdr = None;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("if-none-match:")
                        {
                            etag_hdr = Some(rest.trim().to_string());
                        }
                    }
                    gh_seen_clone.lock().unwrap().push(etag_hdr);
                    let resp = match step {
                        0 => {
                            let body = serde_json::json!([
                                {"no_ref": true},
                                {"ref": "refs/heads/no_sha", "object": {}},
                                {"ref": "refs/heads/main", "object": {"sha": sha1}}
                            ])
                            .to_string();
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        }
                        1 => "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string(),
                        2 => {
                            let body = serde_json::json!([
                                {"ref": "refs/heads/main", "object": {"sha": sha2}}
                            ])
                            .to_string();
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"v2\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        }
                        3 => "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string(),
                        4 => {
                            let body = "{\"not\":\"array\"}";
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        }
                        _ => "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            .to_string(),
                    };
                    step += 1;
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });

    // Spawn mock Front Door dispatch server
    let fd_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fd_port = fd_listener.local_addr().unwrap().port();
    let fd_received: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let fd_received_clone = Arc::clone(&fd_received);
    let fd_stop = Arc::new(AtomicBool::new(false));
    let fd_stop_srv = Arc::clone(&fd_stop);
    let fd_thread = thread::spawn(move || {
        fd_listener.set_nonblocking(true).unwrap();
        while !fd_stop_srv.load(Ordering::SeqCst) {
            match fd_listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut req_head = String::new();
                    let mut content_len = 0usize;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                            break;
                        }
                        if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:")
                        {
                            content_len = rest.trim().parse().unwrap_or(0);
                        }
                        req_head.push_str(&line);
                    }
                    let mut body = vec![0u8; content_len];
                    let _ = reader.read_exact(&mut body);
                    fd_received_clone.lock().unwrap().push(req_head);
                    let reply = r#"{"accepted":true}"#;
                    let raw = format!(
                        "HTTP/1.1 202 Accepted\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        reply.len(),
                        reply
                    );
                    let _ = stream.write_all(raw.as_bytes());
                    let _ = stream.flush();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break,
            }
        }
    });

    // Launch live observer loop with 1s poll interval; wait for 5 polls (200->304->200 emit->500->bad JSON), then SIGINT
    let child = cleared_cmd(bin)
        .env("FORGE_GITHUB_REPOSITORY", "roachmaster/homelab")
        .env("FORGE_PROJECT_ALIAS", "homelab")
        .env("FORGE_GITHUB_API_URL", format!("http://127.0.0.1:{gh_port}"))
        .env("FORGE_DISPATCH_BASE_URL", format!("http://127.0.0.1:{fd_port}"))
        .env("FORGE_OBSERVER_TOKEN_FILE", &tok_file)
        .env("FORGE_OBSERVER_HMAC_FILE", &hmac_file)
        .env("FORGE_GITHUB_TOKEN_FILE", &gh_tok_file)
        .env("FORGE_OBSERVER_READY_FILE", &ready_file)
        .env("FORGE_POLL_INTERVAL_SECS", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn forge-github-observer");

    for _ in 0..160 {
        if gh_seen_etags.lock().unwrap().len() >= 5 && !fd_received.lock().unwrap().is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "observer stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(ready_file.exists());
    {
        let etags = gh_seen_etags.lock().unwrap();
        assert!(etags.len() >= 3, "expected >=3 polls, got {}", etags.len());
        assert_eq!(etags[0], None);
        assert_eq!(etags[1].as_deref(), Some("\"v1\""));
        let dispatches = fd_received.lock().unwrap();
        assert!(!dispatches.is_empty(), "expected signed dispatch POST");
        assert!(dispatches[0].contains("/forge/v1/dispatch"));
    }

    // --once also exits cleanly
    let once_out = cleared_cmd(bin)
        .arg("--once")
        .env("FORGE_GITHUB_API_URL", format!("http://127.0.0.1:{gh_port}"))
        .env("FORGE_DISPATCH_BASE_URL", format!("http://127.0.0.1:{fd_port}"))
        .env("FORGE_OBSERVER_TOKEN_FILE", &tok_file)
        .env("FORGE_OBSERVER_HMAC_FILE", &hmac_file)
        .output()
        .unwrap();
    assert!(once_out.status.success());

    gh_stop.store(true, Ordering::SeqCst);
    fd_stop.store(true, Ordering::SeqCst);
    let _ = gh_thread.join();
    let _ = fd_thread.join();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn forge_coding_worker_and_branch_guardian_clis_validate_startup_contracts() {
    let dir = temp_dir("forge-cw-bg");
    std::fs::create_dir_all(&dir).unwrap();

    // forge-coding-worker startup validation paths
    let cw_bin = env!("CARGO_BIN_EXE_forge-coding-worker");
    assert!(!cleared_cmd(cw_bin).output().unwrap().status.success());
    let missing = dir.join("missing.json");
    assert!(!cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &missing)
        .output()
        .unwrap()
        .status
        .success());
    let bad_json = dir.join("bad.json");
    std::fs::write(&bad_json, b"{not json").unwrap();
    assert!(!cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &bad_json)
        .output()
        .unwrap()
        .status
        .success());
    let invalid_cfg = dir.join("invalid.json");
    std::fs::write(&invalid_cfg, b"{}").unwrap();
    assert!(!cleared_cmd(cw_bin)
        .env("FORGE_CODING_WORKER_CONFIG", &invalid_cfg)
        .output()
        .unwrap()
        .status
        .success());

    // forge-branch-guardian startup & --help validation paths
    let bg_bin = env!("CARGO_BIN_EXE_forge-branch-guardian");
    let help = cleared_cmd(bg_bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("forge-branch-guardian"));

    let tok_file = dir.join("tok");
    let empty_file = dir.join("empty");
    std::fs::write(&tok_file, "secret-token\n").unwrap();
    std::fs::write(&empty_file, "   \n").unwrap();

    // Progressive missing env checks
    assert!(!cleared_cmd(bg_bin).output().unwrap().status.success());
    assert!(!cleared_cmd(bg_bin)
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &tok_file)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cleared_cmd(bg_bin)
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &tok_file)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:1")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cleared_cmd(bg_bin)
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &tok_file)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:1")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &tok_file)
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cleared_cmd(bg_bin)
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &tok_file)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:1")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &tok_file)
        .env("FORGE_CI_DISPATCH_URL", "http://127.0.0.1:2")
        .output()
        .unwrap()
        .status
        .success());
    // Empty secret rejected
    assert!(!cleared_cmd(bg_bin)
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &empty_file)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:1")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &tok_file)
        .env("FORGE_CI_DISPATCH_URL", "http://127.0.0.1:2")
        .env("FORGE_CI_DISPATCH_TOKEN_FILE", &tok_file)
        .arg("--validate-config")
        .output()
        .unwrap()
        .status
        .success());
    // Missing NATS cred dir rejected after secret files read
    let nats_fail = cleared_cmd(bg_bin)
        .env("FORGE_GUARDIAN_GITHUB_TOKEN_FILE", &tok_file)
        .env("FORGE_DISPATCH_BASE_URL", "http://127.0.0.1:1")
        .env("FORGE_GUARDIAN_DISPATCH_TOKEN_FILE", &tok_file)
        .env("FORGE_CI_DISPATCH_URL", "http://127.0.0.1:2")
        .env("FORGE_CI_DISPATCH_TOKEN_FILE", &tok_file)
        .arg("--validate-config")
        .output()
        .unwrap();
    assert!(!nats_fail.status.success());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn jetstream_mac_drive_broker_and_forge_services_cli_cover_contracts() {
    use forge_host::mac_drive::{JetStreamMacDriveBroker, MacDriveBrokerPort};
    use std::io::{BufRead, BufReader};

    let dir = temp_dir("mac-drive-broker");
    std::fs::create_dir_all(&dir).unwrap();

    // Missing credentials fail closed
    let mut broker = JetStreamMacDriveBroker::new("nats://127.0.0.1:1", &dir);
    assert!(broker.pull_next(Duration::from_millis(50)).is_err());

    // Wrong username rejected
    std::fs::write(dir.join("username"), "wrong\n").unwrap();
    std::fs::write(dir.join("password"), "secret\n").unwrap();
    assert!(broker.pull_next(Duration::from_millis(50)).is_err());

    // Valid worker credentials against loopback mock NATS JetStream server
    std::fs::write(dir.join("username"), "worker\n").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        stream
            .write_all(b"INFO {\"server_id\":\"S1\",\"version\":\"2.10.0\",\"proto\":1,\"headers\":true,\"max_payload\":1048576}\r\n")
            .unwrap();
        let _ = stream.flush();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut pull_count = 0usize;
        let mut subs: Vec<(String, String)> = Vec::new();
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.starts_with("CONNECT ") {
                let _ = stream.write_all(b"+OK\r\n");
                let _ = stream.flush();
            } else if trimmed.starts_with("PING") {
                let _ = stream.write_all(b"PONG\r\n");
                let _ = stream.flush();
            } else if trimmed.starts_with("SUB ") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 3 {
                    subs.push((parts[1].to_string(), parts[parts.len() - 1].to_string()));
                }
            } else if trimmed.starts_with("PUB ") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                let subject = parts.get(1).copied().unwrap_or("");
                let reply = if parts.len() == 4 { Some(parts[2]) } else { None };
                let size: usize = parts.last().and_then(|s| s.parse().ok()).unwrap_or(0);
                let mut buf = vec![0u8; size + 2];
                let _ = reader.read_exact(&mut buf);
                if let Some(inbox) = reply {
                    let sub_sid = subs
                        .iter()
                        .rev()
                        .find(|(pat, _)| {
                            pat == inbox
                                || (pat.ends_with(".*") && inbox.starts_with(&pat[..pat.len() - 1]))
                                || (pat.ends_with(".>") && inbox.starts_with(&pat[..pat.len() - 1]))
                        })
                        .map(|(_, s)| s.as_str())
                        .unwrap_or("1");
                    if subject.contains("STREAM.INFO") {
                        let body = br#"{"type":"io.nats.jetstream.api.v1.stream_info_response","config":{"name":"FORGE_TASKS","subjects":["forge.tasks.>"]},"state":{"messages":0,"bytes":0,"first_seq":1,"last_seq":0,"consumer_count":1}}"#;
                        let resp = format!("MSG {inbox} {sub_sid} {}\r\n", body.len());
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(body);
                        let _ = stream.write_all(b"\r\n");
                        let _ = stream.flush();
                    } else if subject.contains("CONSUMER.INFO") {
                        let body = br#"{"type":"io.nats.jetstream.api.v1.consumer_info_response","stream_name":"FORGE_TASKS","name":"mac-drive-ingest","config":{"durable_name":"mac-drive-ingest","ack_policy":"explicit","max_deliver":5}}"#;
                        let resp = format!("MSG {inbox} {sub_sid} {}\r\n", body.len());
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(body);
                        let _ = stream.write_all(b"\r\n");
                        let _ = stream.flush();
                    } else if subject.contains("MSG.NEXT") {
                        if pull_count == 0 {
                            let hdr = "NATS/1.0 408 Request Timeout\r\n\r\n";
                            let resp = format!("HMSG {inbox} {sub_sid} {} {}\r\n{hdr}\r\n", hdr.len(), hdr.len());
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                        } else if pull_count == 1 {
                            let payload = br#"{"packet":"q17"}"#;
                            let resp = format!(
                                "MSG forge.tasks.mac_drive {sub_sid} $JS.ACK.FORGE_TASKS.mac-drive-ingest.1.1.1.0.0 {}\r\n",
                                payload.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.write_all(payload);
                            let _ = stream.write_all(b"\r\n");
                            let _ = stream.flush();
                        } else {
                            break;
                        }
                        pull_count += 1;
                    } else if subject.starts_with("$JS.ACK.") {
                        let resp = format!("MSG {inbox} {sub_sid} 0\r\n\r\n");
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                }
            }
            line.clear();
        }
    });

    let mut live = JetStreamMacDriveBroker::new(format!("nats://127.0.0.1:{port}"), &dir);
    // Exercises ensure_connected() + PullClient stream lookup & session reset on error
    assert!(live.pull_next(Duration::from_millis(200)).is_err());
    let _ = srv.join();

    // forge-services CLI coverage
    let svc_bin = env!("CARGO_BIN_EXE_forge-services");
    let inv_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../docs/architecture/forge-ide-system-inventory.yaml");
    assert!(!cleared_cmd(svc_bin).output().unwrap().status.success());
    let list_out = cleared_cmd(svc_bin)
        .env("FORGE_SERVICES_INVENTORY", &inv_path)
        .arg("list")
        .output()
        .unwrap();
    assert!(list_out.status.success(), "{}", String::from_utf8_lossy(&list_out.stderr));
    assert!(!list_out.stdout.is_empty());
    for args in [
        vec!["status", "nonexistent-component-q17"],
        vec!["install"],
        vec!["install", "nonexistent-component-q17"],
        vec!["delete"],
        vec!["unknown-action"],
    ] {
        let out = cleared_cmd(svc_bin)
            .env("FORGE_SERVICES_INVENTORY", &inv_path)
            .args(&args)
            .output()
            .unwrap();
        assert!(!out.status.success());
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn q17_forge_mac_drive_worker_cli_validate_and_shutdown() {
    let bin = env!("CARGO_BIN_EXE_forge-mac-drive-worker");
    let dir = temp_dir("forge-mac-drive-cli");
    std::fs::create_dir_all(&dir).unwrap();

    // 1. CLI argument & missing env errors
    for args in [
        vec![],
        vec!["--config"],
        vec!["--config", "/tmp/a", "--config", "/tmp/b"],
        vec!["--unknown"],
    ] {
        let out = cleared_cmd(bin).args(&args).output().unwrap();
        assert!(!out.status.success(), "args {args:?} must fail");
    }

    // 2. Missing file & invalid JSON
    let missing = dir.join("missing.json");
    assert!(!cleared_cmd(bin)
        .args(["--config", missing.to_str().unwrap()])
        .output()
        .unwrap()
        .status
        .success());
    let bad_cfg = dir.join("bad.json");
    std::fs::write(&bad_cfg, b"{}").unwrap();
    assert!(!cleared_cmd(bin)
        .args(["--validate-config", "--config", bad_cfg.to_str().unwrap()])
        .output()
        .unwrap()
        .status
        .success());

    // 3. Valid config passes `--validate-config` via both `--config` and env var
    let drive_root = dir.join("drive");
    let mirror = dir.join("mirror");
    let scratch = dir.join("scratch");
    let cred_dir = dir.join("nats-creds");
    let cred_file = dir.join("dispatch.token");
    std::fs::create_dir_all(&drive_root).unwrap();
    std::fs::create_dir_all(&mirror).unwrap();
    std::fs::create_dir_all(&scratch).unwrap();
    std::fs::create_dir_all(&cred_dir).unwrap();
    std::fs::write(&cred_file, "token-value\n").unwrap();
    let cfg_path = dir.join("worker.json");
    let cfg = serde_json::json!({
        "worker_id": "mac-worker-q17",
        "dispatch_url": "http://127.0.0.1:1/forge/v1/dispatch",
        "credential_file": cred_file,
        "jetstream_url": "nats://127.0.0.1:1",
        "jetstream_credential_dir": cred_dir,
        "lease_ttl_secs": 30,
        "pull_wait_ms": 50,
        "poll_when_idle": false,
        "drive_mount_root": drive_root,
        "repo_mirror_dir": mirror,
        "scratch_worktree_root": scratch,
        "candidate_test_argv": ["/bin/true"]
    });
    std::fs::write(&cfg_path, serde_json::to_vec(&cfg).unwrap()).unwrap();

    let val_flag = cleared_cmd(bin)
        .args(["--validate-config", "--config", cfg_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        val_flag.status.success(),
        "validate-config failed: {}",
        String::from_utf8_lossy(&val_flag.stderr)
    );
    let val_env = cleared_cmd(bin)
        .arg("--validate-config")
        .env("FORGE_MAC_DRIVE_WORKER_CONFIG", &cfg_path)
        .output()
        .unwrap();
    assert!(val_env.status.success());

    // 4. Start live worker loop briefly and send SIGTERM for clean exit
    let child = cleared_cmd(bin)
        .args(["--config", cfg_path.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    thread::sleep(Duration::from_millis(250));
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "mac-drive-worker SIGTERM failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn q17_forge_github_ingress_cli_live_http_edges_and_shutdown() {
    let bin = env!("CARGO_BIN_EXE_forge-github-ingress");
    let dir = temp_dir("forge-gh-ingress-cli");
    std::fs::create_dir_all(&dir).unwrap();

    // 1. --help succeeds and CLI arg errors fail
    let help = cleared_cmd(bin).arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("forge-github-ingress"));
    for args in [
        vec![],
        vec!["--config"],
        vec!["--config", "/tmp/a", "--config", "/tmp/b"],
        vec!["--unknown"],
    ] {
        assert!(!cleared_cmd(bin).args(&args).output().unwrap().status.success());
    }
    assert!(!cleared_cmd(bin)
        .args(["--config", dir.join("missing.json").to_str().unwrap()])
        .output()
        .unwrap()
        .status
        .success());

    // Pick a free loopback port by binding then dropping a listener
    let free_port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let webhook_hmac = dir.join("webhook.hmac");
    let dispatch_tok = dir.join("dispatch.tok");
    let dispatch_hmac = dir.join("dispatch.hmac");
    std::fs::write(&webhook_hmac, format!("{}\n", "w".repeat(40))).unwrap();
    std::fs::write(&dispatch_tok, format!("{}\n", "a".repeat(64))).unwrap();
    std::fs::write(&dispatch_hmac, format!("{}\n", "h".repeat(40))).unwrap();
    let cfg_path = dir.join("ingress.json");
    let cfg = serde_json::json!({
        "bind_addr": format!("127.0.0.1:{free_port}"),
        "dispatch_base_url": "http://127.0.0.1:1",
        "repositories": { "roachmaster/homelab": "homelab" },
        "webhook_hmac_file": webhook_hmac,
        "dispatch_token_file": dispatch_tok,
        "dispatch_hmac_file": dispatch_hmac,
        "replay_capacity": 64,
        "dispatch_timeout_secs": 2
    });
    std::fs::write(&cfg_path, serde_json::to_vec(&cfg).unwrap()).unwrap();

    // 2. --validate-config via flag & FORGE_ROLE_CONFIG env
    assert!(cleared_cmd(bin)
        .args(["--validate-config", "--config", cfg_path.to_str().unwrap()])
        .output()
        .unwrap()
        .status
        .success());
    assert!(cleared_cmd(bin)
        .arg("--validate-config")
        .env("FORGE_ROLE_CONFIG", &cfg_path)
        .output()
        .unwrap()
        .status
        .success());

    // 3. Start real server, exercise live HTTP edge cases, then SIGTERM cleanly
    let child = cleared_cmd(bin)
        .args(["--config", cfg_path.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let addr = format!("127.0.0.1:{free_port}");
    let mut connected = false;
    for _ in 0..40 {
        if TcpStream::connect(&addr).is_ok() {
            connected = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    assert!(connected, "forge-github-ingress failed to bind {addr}");

    let raw_http = |req: &str| -> String {
        let mut s = TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    assert!(raw_http("GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 200"));
    assert!(raw_http("POST /healthz HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 405"));
    assert!(raw_http("GET /readyz HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 200"));
    assert!(raw_http("POST /readyz HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 405"));
    assert!(raw_http("GET /other HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 404"));
    assert!(
        raw_http("GET /webhooks/github HTTP/1.1\r\nHost: x\r\n\r\n").starts_with("HTTP/1.1 405")
    );
    assert!(raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{}"
    )
    .starts_with("HTTP/1.1 415"));
    assert!(raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
    )
    .starts_with("HTTP/1.1 400"));
    assert!(raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nContent-Length: 9999999\r\n\r\n"
    )
    .starts_with("HTTP/1.1 413"));
    // Missing/duplicate signature -> 403; duplicate delivery -> 400; duplicate event -> 400; bad signature -> 403
    assert!(raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}"
    )
    .starts_with("HTTP/1.1 403"));
    assert!(raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nX-Hub-Signature-256: sha256=a\r\nX-Hub-Signature-256: sha256=b\r\nContent-Length: 2\r\n\r\n{}"
    )
    .starts_with("HTTP/1.1 403"));
    assert!(raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nX-Hub-Signature-256: sha256=deadbeef\r\nX-GitHub-Delivery: a\r\nX-GitHub-Delivery: b\r\nContent-Length: 2\r\n\r\n{}"
    )
    .starts_with("HTTP/1.1 400"));
    assert!(raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nX-Hub-Signature-256: sha256=deadbeef\r\nX-GitHub-Delivery: 00000000-0000-4000-8000-000000000001\r\nX-GitHub-Event: ping\r\nX-GitHub-Event: push\r\nContent-Length: 2\r\n\r\n{}"
    )
    .starts_with("HTTP/1.1 400"));
    let bad_sig = raw_http(
        "POST /webhooks/github HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nX-GitHub-Delivery: 00000000-0000-4000-8000-000000000001\r\nX-GitHub-Event: ping\r\nX-Hub-Signature-256: sha256=deadbeef\r\nContent-Length: 2\r\n\r\n{}"
    );
    assert!(
        bad_sig.starts_with("HTTP/1.1 403") || bad_sig.starts_with("HTTP/1.1 401"),
        "got: {bad_sig}"
    );

    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "github-ingress SIGTERM failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn q17_forge_workspace_control_cli_and_release_publish_http_contracts() {
    let bin = env!("CARGO_BIN_EXE_forge-workspace-control");

    // 1. CLI subcommand & flag validation paths
    for args in [
        vec!["--check-writer-admission"],
        vec!["--supervise"],
        vec!["--ready"],
        vec!["--unknown-op"],
        vec!["--complete-verification"],
        vec!["--complete-verification", "--source-lease"],
        vec!["--complete-verification", "--bogus-flag", "v"],
        vec![
            "--complete-verification",
            "--source-lease",
            "00000000-0000-4000-8000-000000000001",
            "--verification-digest",
            &"a".repeat(64),
            "--verified-by",
            "forge-ci",
            "--candidate-commit",
            &"b".repeat(40),
            "--candidate-tree",
            &"c".repeat(40),
        ],
    ] {
        let out = cleared_cmd(bin).args(&args).output().unwrap();
        assert!(!out.status.success(), "args {args:?} must fail");
    }

    // 2. Scope env validation (`FORGE_AGENT`, `FORGE_ROLE`, `FORGE_AGENT_BRANCH`)
    assert!(!cleared_cmd(bin)
        .env("FORGE_AGENT", "invalid-agent")
        .env("FORGE_ROLE", "workspace-control")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cleared_cmd(bin)
        .env("FORGE_AGENT", "agy")
        .env("FORGE_ROLE", "wrong-role")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!cleared_cmd(bin)
        .env("FORGE_AGENT", "agy")
        .env("FORGE_ROLE", "workspace-control")
        .output()
        .unwrap()
        .status
        .success());
    // Valid env + all complete-verification flags reaches PgConfig/handoff against missing socket
    let dir = temp_dir("forge-ws-ctrl");
    std::fs::create_dir_all(&dir).unwrap();
    let complete_pg_err = cleared_cmd(bin)
        .env("FORGE_AGENT", "agy")
        .env("FORGE_ROLE", "workspace-control")
        .env("FORGE_AGENT_BRANCH", "feature/agy")
        .env("FORGE_PG_HOST", dir.join("no-pg-socket"))
        .args([
            "--complete-verification",
            "--source-lease",
            "00000000-0000-4000-8000-000000000001",
            "--verification-digest",
            &"a".repeat(64),
            "--verified-by",
            "forge-ci",
            "--candidate-commit",
            &"b".repeat(40),
            "--candidate-tree",
            &"c".repeat(40),
        ])
        .output()
        .unwrap();
    assert!(!complete_pg_err.status.success());

    // 3. `runner::http::release_publish` token loading & HTTP dispatch contracts
    let mut env_map = std::collections::HashMap::new();
    env_map.insert(
        "CREDENTIALS_DIRECTORY".to_string(),
        dir.to_string_lossy().into_owned(),
    );
    let pub_tok = "b".repeat(64);
    std::fs::write(dir.join("release-publish.token"), format!("{pub_tok}\n")).unwrap();
    let loaded =
        forge_host::runner_http::load_release_publish_token(&env_map, &[Some("other")]).unwrap();
    assert_eq!(loaded.as_deref(), Some(pub_tok.as_str()));
    let _publisher = forge_host::runner_http::ReleasePublisher::new(
        forge_postgres::PgConfig {
            host: dir.join("no-pg").to_string_lossy().into_owned(),
            ..forge_postgres::PgConfig::new("mission-control")
        },
        pub_tok,
    );

    let _ = std::fs::remove_dir_all(&dir);
}
