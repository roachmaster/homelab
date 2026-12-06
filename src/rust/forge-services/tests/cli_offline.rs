//! Offline tests for `forge-services` CLI (`list`, `status`, usage, unknown commands).

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(1);

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

#[test]
fn forge_services_cli_handles_list_status_validation_and_errors_offline() {
    let bin = env!("CARGO_BIN_EXE_forge-services");
    let dir = temp_dir("forge-svc-cli");
    std::fs::create_dir_all(&dir).unwrap();
    let inv = dir.join("inventory.yaml");
    std::fs::write(
        &inv,
        r#"version: 1
components:
  - id: worker-other
    placement: laptop
    listeners: []
"#,
    )
    .unwrap();

    // Missing args -> exit 1
    let no_args = Command::new(bin)
        .stdin(Stdio::null())
        .env("FORGE_SERVICES_INVENTORY", &inv)
        .output()
        .unwrap();
    assert!(!no_args.status.success());

    // Valid `list` -> exit 0
    let listed = Command::new(bin)
        .stdin(Stdio::null())
        .env("FORGE_SERVICES_INVENTORY", &inv)
        .arg("list")
        .output()
        .unwrap();
    assert!(listed.status.success());

    // Unknown component on `status` -> exit 1
    let unknown_comp = Command::new(bin)
        .stdin(Stdio::null())
        .env("FORGE_SERVICES_INVENTORY", &inv)
        .args(["status", "missing-svc"])
        .output()
        .unwrap();
    assert!(!unknown_comp.status.success());

    // Non-mission-control component on `status` -> exit 1
    let non_mc = Command::new(bin)
        .stdin(Stdio::null())
        .env("FORGE_SERVICES_INVENTORY", &inv)
        .args(["status", "worker-other"])
        .output()
        .unwrap();
    assert!(!non_mc.status.success());

    // Unknown subcommand -> exit 1
    let bad_cmd = Command::new(bin)
        .stdin(Stdio::null())
        .env("FORGE_SERVICES_INVENTORY", &inv)
        .arg("bogus")
        .output()
        .unwrap();
    assert!(!bad_cmd.status.success());

    // Missing inventory file -> exit 1
    let bad_inv = Command::new(bin)
        .stdin(Stdio::null())
        .env("FORGE_SERVICES_INVENTORY", dir.join("missing.yaml"))
        .arg("list")
        .output()
        .unwrap();
    assert!(!bad_inv.status.success());

    let _ = std::fs::remove_dir_all(&dir);
}
