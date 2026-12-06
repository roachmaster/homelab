use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-host-runner-7c3-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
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

fn runner_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-runner"));
    cmd.stdin(Stdio::null());
    cmd.env_remove("FORGE_RUNNER_PORT")
        .env_remove("FORGE_RUNNER_API_ONLY")
        .env_remove("FORGE_RUNNER_WORK_CONFIG")
        .env_remove("FORGE_RUNNER_USAGE_CONFIG")
        .env_remove("FORGE_RUNNER_JENKINS_CONFIG")
        .env_remove("FORGE_RUNNER_MODE")
        .env_remove("FORGE_RUNNER_MODEL")
        .env_remove("CREDENTIALS_DIRECTORY");
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

#[test]
fn forge_runner_binary_fails_closed_on_invalid_port_credentials_and_configs() {
    // 1. Invalid listener port
    for port in ["abc", "0", "99999"] {
        let out = runner_cmd()
            .env("FORGE_RUNNER_PORT", port)
            .output()
            .unwrap();
        assert!(!out.status.success());
    }

    // 2. Missing CREDENTIALS_DIRECTORY
    let no_cred = runner_cmd()
        .env("FORGE_RUNNER_PORT", "18099")
        .env_remove("CREDENTIALS_DIRECTORY")
        .output()
        .unwrap();
    assert!(!no_cred.status.success());

    // 3. Invalid / missing runner.token
    let dir = TempDir::new().unwrap();
    let missing_tok = runner_cmd()
        .env("FORGE_RUNNER_PORT", "18099")
        .env("CREDENTIALS_DIRECTORY", dir.path())
        .output()
        .unwrap();
    assert!(!missing_tok.status.success());

    fs::write(dir.path().join("runner.token"), "short").unwrap();
    let short_tok = runner_cmd()
        .env("FORGE_RUNNER_PORT", "18099")
        .env("CREDENTIALS_DIRECTORY", dir.path())
        .output()
        .unwrap();
    assert!(!short_tok.status.success());

    // 4. Valid runner.token, bad FORGE_RUNNER_WORK_CONFIG / FORGE_RUNNER_USAGE_CONFIG / FORGE_RUNNER_JENKINS_CONFIG
    fs::write(dir.path().join("runner.token"), "a".repeat(64)).unwrap();
    for (k, v) in [
        ("FORGE_RUNNER_WORK_CONFIG", "/nonexistent/work.json"),
        ("FORGE_RUNNER_USAGE_CONFIG", "/nonexistent/usage.json"),
        ("FORGE_RUNNER_JENKINS_CONFIG", "/nonexistent/jenkins.json"),
    ] {
        let out = runner_cmd()
            .env("FORGE_RUNNER_PORT", "18099")
            .env("CREDENTIALS_DIRECTORY", dir.path())
            .env(k, v)
            .output()
            .unwrap();
        assert!(!out.status.success(), "expected failure for {k}");
    }
}
