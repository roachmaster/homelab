use std::path::PathBuf;
use std::process::Command;

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_forge-k8s"))
}

fn chart_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../src/resources/deploy/k8s/charts")
        .canonicalize()
        .unwrap()
}

#[test]
fn forge_k8s_cli_help_describe_and_offline_validation_commands() {
    let help = bin().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage:"));

    let no_args = bin().output().unwrap();
    assert!(!no_args.status.success());

    let desc = bin().arg("describe").output().unwrap();
    assert!(desc.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&desc.stdout).unwrap();
    assert!(parsed.as_array().is_some_and(|a| !a.is_empty()));

    let dir = std::env::temp_dir().join(format!("fk8s-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let cfg_path = dir.join("k8s.yaml");
    let cfg = serde_yaml_ng::to_string(&forge_k8s::config::K8sConfig::default()).unwrap();
    std::fs::write(&cfg_path, cfg).unwrap();

    let valid = bin()
        .args(["validate-config", cfg_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        valid.status.success(),
        "{}",
        String::from_utf8_lossy(&valid.stderr)
    );

    let bad_cfg = dir.join("bad.yaml");
    std::fs::write(&bad_cfg, "k3s: [not a map").unwrap();
    assert!(!bin()
        .args(["validate-config", bad_cfg.to_str().unwrap()])
        .output()
        .unwrap()
        .status
        .success());

    // Offline schema commands + safety-opt-in errors + missing-arg branches
    let sql_dir = dir.join("sql");
    std::fs::create_dir_all(&sql_dir).unwrap();
    std::fs::write(sql_dir.join("001_init.sql"), "SELECT 1;\n").unwrap();
    let _ = bin()
        .args([
            "postgres-schema-check",
            "--sql-root",
            sql_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();

    assert!(!bin().arg("install").output().unwrap().status.success());
    assert!(!bin().arg("live-smoke").output().unwrap().status.success());
    assert!(!bin()
        .args(["host-service", "ci", "bogus"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["agent-smoke-check", "bogus"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["base-image", "unknown"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["load-balancer", "plan"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["tunnel-origin"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["fixture-remove"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["helm-status"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["helm-remove"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["runtime-release-stage"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["runtime-release-promote"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["runtime-release-verify-ci"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["postgres-tcp-forward", "bogus"])
        .output()
        .unwrap()
        .status
        .success());
    assert!(!bin()
        .args(["unknown-subcmd"])
        .output()
        .unwrap()
        .status
        .success());

    let _ = chart_root();
    let _ = std::fs::remove_dir_all(&dir);
}
