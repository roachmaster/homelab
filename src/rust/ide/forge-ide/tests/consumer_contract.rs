//! Compile a separate package, not an example or private-module inclusion.
use std::{collections::BTreeSet, path::PathBuf, process::Command};

fn cargo(args: &[&str]) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Keep nested builds outside the enclosing Cargo invocation's target directory.
    let target = std::env::var_os("FORGE_PUBLIC_CONSUMER_TARGET_DIR")
        .filter(|path| !path.is_empty())
        .map_or_else(|| root.join("target/public-consumer"), PathBuf::from);
    let manifest = root.join("tests/consumer/Cargo.toml");
    let output = Command::new(env!("CARGO"))
        .args(args)
        .arg("--manifest-path")
        .arg(manifest)
        .args(["--offline", "--locked"])
        .env("CARGO_TARGET_DIR", target)
        .output()
        .expect("run Cargo for the standalone public consumer");
    assert!(
        output.status.success(),
        "consumer cargo {args:?} failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("Cargo output is UTF-8")
}

fn names(output: &str) -> BTreeSet<&str> {
    output
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect()
}

#[test]
fn external_consumer_imports_ide_and_omits_parser_when_unselected() {
    let mut tests = vec!["test", "--no-default-features", "--features", "inspection"];
    if !cfg!(debug_assertions) {
        tests.push("--release");
    }
    cargo(&tests);
    let mut remote_tests = vec![
        "test",
        "--no-default-features",
        "--features",
        "remote-inspection",
    ];
    if !cfg!(debug_assertions) {
        remote_tests.push("--release");
    }
    cargo(&remote_tests);
    let base = [
        "tree",
        "--edges",
        "normal",
        "--prefix",
        "none",
        "--format",
        "{p}",
        "--no-default-features",
    ];
    assert_eq!(
        names(&cargo(&base)),
        BTreeSet::from(["ide-public-consumer"])
    );
    let mut selected = base.to_vec();
    selected.extend(["--features", "inspection"]);
    let selected_output = cargo(&selected);
    let selected_names = names(&selected_output);
    assert!(selected_names.contains("forge-ide"));
    assert!(selected_names.contains("syn"));
    assert!(!selected_names.contains("serde_yaml_ng"));
    // The bridge is a forge-core module now, so the tree can no longer show
    // its absence: forge-core travels with forge-ide. The inspection profile
    // still does not use the bridge module — that use is gated by
    // forge-ide's `cli` feature, which inspection does not enable.
    assert!(selected_names.contains("forge-core"));
    let mut remote = base.to_vec();
    remote.extend(["--features", "remote-inspection"]);
    let remote_output = cargo(&remote);
    let remote_names = names(&remote_output);
    assert!(remote_names.contains("forge-remote"));
    for absent in [
        "forge-remote-https",
        "hyper",
        "rustls",
        "serde_yaml_ng",
        "serde_json",
    ] {
        assert!(!remote_names.contains(absent), "{absent}");
    }
}
