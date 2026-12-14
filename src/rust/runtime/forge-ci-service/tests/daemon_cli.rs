use serde_json::json;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("q17-ci-{prefix}-{}-{seq}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Self(p)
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

// =========================================================================
// 7. `forge-ci-service` binary CLI, graceful shutdown & HTTP edge contracts
// =========================================================================

#[test]
fn q17_forge_ci_service_cli_lifecycle_and_http_edge_contracts() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;

    let bin = env!("CARGO_BIN_EXE_forge-ci-service");

    // 1. CLI argument & env validation errors.
    for args in [
        vec![],
        vec!["--config"],
        vec!["--config", "/tmp/a", "extra"],
        vec!["--unknown"],
    ] {
        let out = Command::new(bin)
            .env_remove("FORGE_CI_SERVICE_CONFIG")
            .args(&args)
            .output()
            .unwrap();
        assert!(!out.status.success(), "args {args:?} must fail");
    }

    // 2. Start real Planning-mode daemon via FORGE_CI_SERVICE_CONFIG, exercise HTTP edge contracts, then SIGTERM.
    let tmp = TempDir::new("ci-service-bin");
    let token = "q17-service-bearer-token-0123456789abcdef";
    let token_path = tmp.path().join("token.txt");
    fs::write(&token_path, format!("{token}\n")).unwrap();
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
    let cfg_path = tmp.path().join("planning.json");
    let cfg_json = json!({
        "bind_addr": "127.0.0.1:0",
        "state_dir": tmp.path().join("state"),
        "results_root": tmp.path().join("results"),
        "token_file": token_path,
        "mode": "planning",
        "policy_sha256": forge_ci_common::native_policy::native_policy_sha256()
    });
    fs::write(&cfg_path, serde_json::to_vec(&cfg_json).unwrap()).unwrap();

    let mut child = Command::new(bin)
        .env("FORGE_CI_SERVICE_CONFIG", &cfg_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut first_line = String::new();
    reader.read_line(&mut first_line).unwrap();
    let boot: serde_json::Value = serde_json::from_str(&first_line).expect("startup json");
    assert_eq!(boot["service"], "forge-ci-service");
    assert_eq!(boot["mode"], "planning");
    let addr = boot["bind_addr"].as_str().unwrap().to_string();

    let raw_http = |req: &str| -> String {
        let mut s = TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    // 2a. Transfer-Encoding rejected (400)
    let r_te = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
    ));
    assert!(r_te.starts_with("HTTP/1.1 400"), "got: {r_te}");

    // 2b. Duplicate Content-Length rejected (400)
    let r_dup = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}"
    ));
    assert!(r_dup.starts_with("HTTP/1.1 400"), "got: {r_dup}");

    // 2c. Oversized Content-Length rejected (413)
    let r_big = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: 99999999\r\n\r\n"
    ));
    assert!(r_big.starts_with("HTTP/1.1 413"), "got: {r_big}");

    // 2d. Non-numeric Content-Length rejected (400)
    let r_bad_len = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: nope\r\n\r\n"
    ));
    assert!(r_bad_len.starts_with("HTTP/1.1 400"), "got: {r_bad_len}");

    // 2e. Wrong Content-Type rejected (415)
    let r_ct = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: forge.ci.status\r\nForge-Request-Id: req-1\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{{}}"
    ));
    assert!(r_ct.starts_with("HTTP/1.1 415"), "got: {r_ct}");

    // 2f. Unknown route rejected (404)
    let r_404 = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: forge.ci.nope\r\nForge-Request-Id: req-2\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    ));
    assert!(r_404.starts_with("HTTP/1.1 404"), "got: {r_404}");

    // 2f2. Wrong method on dispatch (405) & NUL byte in payload (400) & /health
    let r_405 = raw_http(&format!(
        "GET /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(r_405.starts_with("HTTP/1.1 405"), "got: {r_405}");
    let r_nul = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: forge.ci.status\r\nForge-Request-Id: req-3\r\nContent-Type: application/json\r\nContent-Length: 16\r\n\r\n{{\"a\":\"b\\u0000\"}}"
    ));
    assert!(r_nul.starts_with("HTTP/1.1 400"), "got: {r_nul}");
    let r_health = raw_http(&format!(
        "GET /health HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(r_health.starts_with("HTTP/1.1 200"), "got: {r_health}");

    // 2g. Invalid history query params & HTML history view
    let r_hist_bad_status = raw_http(&format!(
        "GET /v1/history?status=notastatus HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(
        r_hist_bad_status.starts_with("HTTP/1.1 400"),
        "got: {r_hist_bad_status}"
    );

    let r_hist_bad_key = raw_http(&format!(
        "GET /v1/history?foo=bar HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(
        r_hist_bad_key.starts_with("HTTP/1.1 400"),
        "got: {r_hist_bad_key}"
    );

    let r_hist_html = raw_http(&format!(
        "GET /v1/history?status=passed&limit=5&branch_scope=branch/a%3Cb HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nAccept: text/html\r\n\r\n"
    ));
    assert!(
        r_hist_html.starts_with("HTTP/1.1 200"),
        "got: {r_hist_html}"
    );

    // 2h. Graceful SIGTERM shutdown exits 0.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "planning daemon should exit 0 on SIGTERM");

    // 3. Start real Verification-mode daemon with `--config` and `order2_command`, then SIGTERM.
    let v_cfg_path = tmp.path().join("verification.json");
    let fake_cmd = tmp.path().join("fake-verifier.sh");
    fs::write(&fake_cmd, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&fake_cmd, fs::Permissions::from_mode(0o755)).unwrap();
    let v_cfg = json!({
        "bind_addr": "127.0.0.1:0",
        "state_dir": tmp.path().join("v-state"),
        "results_root": tmp.path().join("v-results"),
        "token_file": token_path,
        "mode": "verification",
        "check_command": [fake_cmd.to_str().unwrap()],
        "order2_command": fake_cmd.to_str().unwrap(),
        "policy_sha256": forge_ci_common::native_policy::native_policy_sha256()
    });
    fs::write(&v_cfg_path, serde_json::to_vec(&v_cfg).unwrap()).unwrap();
    let mut v_child = Command::new(bin)
        .args(["--config", v_cfg_path.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut v_reader = BufReader::new(v_child.stdout.take().unwrap());
    let mut v_line = String::new();
    v_reader.read_line(&mut v_line).unwrap();
    let v_boot: serde_json::Value =
        serde_json::from_str(&v_line).expect("verification startup json");
    assert_eq!(v_boot["mode"], "verification");
    assert!(v_boot["verification_profile"].is_string());
    let v_addr = v_boot["bind_addr"].as_str().unwrap().to_string();
    let mut vs = TcpStream::connect(&v_addr).unwrap();
    vs.set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    vs.write_all(
        format!("GET /health HTTP/1.1\r\nHost: {v_addr}\r\nAuthorization: Bearer {token}\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    let _ = vs.shutdown(std::net::Shutdown::Write);
    let mut v_resp = String::new();
    let _ = vs.read_to_string(&mut v_resp);
    assert!(v_resp.starts_with("HTTP/1.1 200"), "got: {v_resp}");
    // Allow forge-ci-service main() to finish installing ctrlc::set_handler (which runs after startup JSON println!).
    std::thread::sleep(std::time::Duration::from_millis(150));
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(v_child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let v_status = v_child.wait().unwrap();
    assert!(
        v_status.success(),
        "verification daemon should exit 0 on SIGTERM, got {v_status}"
    );
}

#[test]
fn daemon_cli_rejects_invalid_inputs() {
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
