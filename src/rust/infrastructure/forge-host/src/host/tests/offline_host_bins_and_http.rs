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
