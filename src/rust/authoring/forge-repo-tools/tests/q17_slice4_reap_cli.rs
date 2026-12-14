//! Q17 Slice 4 behavioral tests for `forge-repo reap-cargo-targets` CLI (`reap_subcmd.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("q17-reap-{prefix}-{}-{seq}", std::process::id()));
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

fn forge_repo_cmd() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forge-repo"));
    cmd.stdin(Stdio::null());
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    cmd
}

#[test]
fn reap_cargo_targets_cli_handles_help_usage_errors_text_and_json_modes() {
    let tmp = TempDir::new("cli");

    // 1. --help prints usage and exits 0
    let help = forge_repo_cmd()
        .args(["reap-cargo-targets", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success(), "stderr: {}", String::from_utf8_lossy(&help.stderr));
    assert!(String::from_utf8_lossy(&help.stdout).contains("forge-repo reap-cargo-targets"));

    // 2. Usage validation errors for missing/bad flag values and conflicting flags
    for bad_args in [
        vec!["reap-cargo-targets", "--scan-root"],
        vec!["reap-cargo-targets", "--scan-root", "-bad"],
        vec!["reap-cargo-targets", "--canonical-target"],
        vec!["reap-cargo-targets", "--max-bytes"],
        vec!["reap-cargo-targets", "--max-bytes", "not-a-num"],
        vec!["reap-cargo-targets", "--low-water-bytes", "abc"],
        vec!["reap-cargo-targets", "--active-grace-secs", "abc"],
        vec!["reap-cargo-targets", "--test-bin-ttl-secs", "abc"],
        vec!["reap-cargo-targets", "--incremental-ttl-secs", "abc"],
        vec!["reap-cargo-targets", "--max-age-secs", "abc"],
        vec!["reap-cargo-targets", "--dry-run", "--enforce"],
        vec!["reap-cargo-targets", "--enforce", "--dry-run"],
        vec!["reap-cargo-targets", "--format"],
        vec!["reap-cargo-targets", "--format", "yaml"],
        vec!["reap-cargo-targets", "--unknown-flag"],
    ] {
        let out = forge_repo_cmd().args(&bad_args).output().unwrap();
        assert!(
            !out.status.success(),
            "expected usage failure for {bad_args:?}"
        );
    }

    // 3. Seed a canonical target dir (with stale incremental + test bin + active lock)
    //    plus a redundant peer target dir to exercise both skipped and reaped report lines.
    let scan_root = tmp.path().join("rust");
    let canonical = scan_root.join("target");
    let peer_target = scan_root.join("peer/target");
    fs::create_dir_all(canonical.join("debug/incremental/old_crate")).unwrap();
    fs::write(
        canonical.join("debug/incremental/old_crate/data.bin"),
        vec![b'x'; 4096],
    )
    .unwrap();
    fs::create_dir_all(canonical.join("debug/deps")).unwrap();
    fs::write(
        canonical.join("debug/deps/demo_test-0123456789abcdef"),
        vec![b'y'; 2048],
    )
    .unwrap();
    fs::write(canonical.join(".rustc_info.json"), b"{}").unwrap();

    fs::create_dir_all(peer_target.join("debug")).unwrap();
    fs::write(peer_target.join(".rustc_info.json"), b"{}").unwrap();
    fs::write(peer_target.join("debug/blob.bin"), vec![b'z'; 4096]).unwrap();

    // Active target directory (with fresh .cargo-lock -> skipped if active_grace_secs > 0)
    let active_target = scan_root.join("active/target");
    fs::create_dir_all(&active_target).unwrap();
    fs::write(active_target.join(".rustc_info.json"), b"{}").unwrap();
    fs::write(active_target.join(".cargo-lock"), b"").unwrap();

    // 4. Dry-run text report with all flags specified
    let dry_text = forge_repo_cmd()
        .args([
            "reap-cargo-targets",
            "--scan-root",
            scan_root.to_str().unwrap(),
            "--canonical-target",
            canonical.to_str().unwrap(),
            "--max-bytes",
            "1024",
            "--low-water-bytes",
            "512",
            "--active-grace-secs",
            "0",
            "--test-bin-ttl-secs",
            "0",
            "--incremental-ttl-secs",
            "0",
            "--max-age-secs",
            "0",
            "--dry-run",
            "--format",
            "text",
        ])
        .output()
        .unwrap();
    assert!(
        dry_text.status.success(),
        "dry-run failed: {}",
        String::from_utf8_lossy(&dry_text.stderr)
    );
    let stdout = String::from_utf8_lossy(&dry_text.stdout);
    assert!(stdout.contains("Cargo target reaper [dry-run]:"), "{stdout}");
    assert!(stdout.contains("bytes_before="), "{stdout}");
    // Dry-run leaves peer_target intact
    assert!(peer_target.exists());

    // 5. Dry-run with active-grace-secs > 0 and --keep-peer-targets triggers skip lines
    let skip_text = forge_repo_cmd()
        .args([
            "reap-cargo-targets",
            "--scan-root",
            scan_root.to_str().unwrap(),
            "--canonical-target",
            canonical.to_str().unwrap(),
            "--active-grace-secs",
            "3600",
            "--keep-peer-targets",
            "--format",
            "text",
        ])
        .output()
        .unwrap();
    assert!(
        skip_text.status.success(),
        "skip-text failed: {}",
        String::from_utf8_lossy(&skip_text.stderr)
    );
    let skip_out = String::from_utf8_lossy(&skip_text.stdout);
    assert!(skip_out.contains("skip ["), "{skip_out}");

    // 6. Enforce mode with --format json actually reclaims redundant peer target
    let enforce_json = forge_repo_cmd()
        .args([
            "reap-cargo-targets",
            "--scan-root",
            scan_root.to_str().unwrap(),
            "--canonical-target",
            canonical.to_str().unwrap(),
            "--max-bytes",
            "1024",
            "--low-water-bytes",
            "512",
            "--active-grace-secs",
            "0",
            "--test-bin-ttl-secs",
            "0",
            "--incremental-ttl-secs",
            "0",
            "--max-age-secs",
            "0",
            "--enforce",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        enforce_json.status.success(),
        "enforce failed: {}",
        String::from_utf8_lossy(&enforce_json.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&enforce_json.stdout).expect("valid JSON report");
    assert_eq!(parsed["mode"], "enforce");
    assert!(parsed["targets_discovered"].as_u64().unwrap_or(0) >= 2);
}
