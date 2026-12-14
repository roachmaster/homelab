use std::path::PathBuf;
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_forge-repo"))
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap()
}

#[test]
fn check_deps_verifies_the_shipping_metadata_and_isolated_profiles_offline() {
    let out = bin()
        .arg("check-deps")
        .arg(repo_root().join("src/rust"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let packages_checked = stdout.lines().find_map(|line| {
        line.strip_prefix("PASS: ")?
            .strip_suffix(" workspace packages satisfy the direct dependency policy and acyclic package graph")?
            .parse::<usize>()
            .ok()
    });
    assert!(packages_checked.is_some_and(|count| count > 0), "{stdout}");
    assert!(
        stdout.contains("40 independently resolved consumer profiles"),
        "{stdout}"
    );
}

#[test]
fn forge_repo_cli_offline_subcommands_cover_help_checks_and_delivery_errors() {
    let help = bin().arg("--help").output().unwrap();
    assert!(help.status.success());

    assert!(!bin().output().unwrap().status.success());
    assert!(!bin()
        .arg("unknown-subcmd")
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin().args(["ui", "bad"]).output().unwrap().status.success());
    assert!(!bin()
        .args(["ui", "build", "extra"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(bin()
        .args(["game-cook", "--help"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["game-cook", "--bogus"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(bin()
        .args(["release-assets", "--help"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["release-assets", "extra"])
        .output()
        .unwrap()
        .status
        .success());
    let ui_qa_bad = bin().args(["ui-qa", "extra"]).output().unwrap();
    assert_eq!(ui_qa_bad.status.code(), Some(2));

    let root = repo_root();
    let rust = root.join("src/rust");

    // Offline guard subcommands against a small crate subset (avoid full-tree scans inside unit tests)
    let small_root = rust.join("kernel/forge-core");
    let _ = bin()
        .args(["check-imports", "--root", small_root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(bin()
        .args([
            "rust-ast",
            small_root.to_str().unwrap(),
            "--max-lines",
            "999"
        ])
        .output()
        .unwrap()
        .status
        .success());
    let _ = bin()
        .args(["check-process-exec", "--root", small_root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(bin()
        .args(["boot-check", "--help"])
        .output()
        .unwrap()
        .status
        .success());
    let _ = bin()
        .args([
            "audit-postgres-connections",
            "--root",
            small_root.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    // pin-check error + valid JSON/text checks
    assert!(!bin()
        .args(["pin-check", "--unknown"])
        .output()
        .unwrap()
        .status
        .success());
    let digest = "0".repeat(64);
    let head = "1".repeat(40);
    let pin = bin()
        .args([
            "pin-check",
            "--task-base",
            &head,
            "--main-tip",
            &head,
            "--workflow-digest",
            &digest,
            "--recipe-digest",
            &digest,
            "--generation",
            "1",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        pin.status.success(),
        "{}",
        String::from_utf8_lossy(&pin.stderr)
    );

    // Delivery subcommands error paths + offline fixture calls
    assert!(!bin()
        .args(["record-takeover"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["record-takeover", "--format", "xml"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["release-procedure"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["release-procedure", "--dry-run", "--execute"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["release-procedure", "--format", "xml"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["pre-ci-gate", "--unknown"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["pre-ci-gate", "--max-files", "abc"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["pre-ci-gate", "--max-lines", "abc"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["pre-ci-gate", "--format", "xml"])
        .output()
        .unwrap()
        .status
        .success());

    let dir = std::env::temp_dir().join(format!("frepo-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cp = dir.join("checkpoint.md");
    std::fs::write(&cp, "# Checkpoint\nstatus: ok\n").unwrap();
    let req = dir.join("takeover.json");
    std::fs::write(&req, r#"{"actor_id":"agy","workflow_state_after":"Frozen","reason":"test","freeze_automation":true}"#).unwrap();
    let _ = bin()
        .args([
            "record-takeover",
            "--checkpoint",
            cp.to_str().unwrap(),
            "--request",
            req.to_str().unwrap(),
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    let _ = bin()
        .args([
            "release-procedure",
            "--checkpoint",
            cp.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
