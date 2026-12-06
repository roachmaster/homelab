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
            "forge-repo-7c3-{}-{nanos}-{seq}",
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

fn bin_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-repo"));
    cmd.stdin(Stdio::null());
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

#[test]
fn cli_handles_subcommand_validation_and_offline_utilities() {
    let dir = TempDir::new().unwrap();

    // Empty / invalid subcommand & usage
    for args in [
        &[][..],
        &["unknown-subcommand"][..],
        &["ast-yaml", "--bad"][..],
        &["affected"][..],
        &["affected", "build", "--bogus"][..],
        &["affected-plan-check", "only-one-arg"][..],
        &["cargo"][..],
        &["ui"][..],
        &["ui", "bogus"][..],
        &["ui-qa", "unexpected"][..],
        &["pin-check", "--bogus"][..],
        &["pin-check", "--format", "xml"][..],
        &["pin-check"][..],
    ] {
        let out = bin_cmd().args(args).output().unwrap();
        assert!(!out.status.success(), "expected failure for {args:?}");
    }

    // pin-check offline success (text and json)
    let sha = "a".repeat(40);
    let dig = "b".repeat(64);
    for fmt in ["text", "json"] {
        let out = bin_cmd()
            .args([
                "pin-check",
                "--task-base",
                &sha,
                "--main-tip",
                &sha,
                "--workflow-digest",
                &dig,
                "--recipe-digest",
                &dig,
                "--generation",
                "1",
                "--format",
                fmt,
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "pin-check ({fmt}) failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // affected-plan-check against temp plan yaml
    let plan = dir.path().join("plan.yaml");
    fs::write(&plan, "deferred: []\n").unwrap();
    let _ = bin_cmd()
        .args(["affected-plan-check", plan.to_str().unwrap(), "check"])
        .output()
        .unwrap();
}
