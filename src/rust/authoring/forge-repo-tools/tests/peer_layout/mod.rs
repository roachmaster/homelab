//! Rehearse a committed shipping checkout with the real manifests, lockfiles and Cargo.
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn checked(command: &mut Command) -> String {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

struct Checkout(PathBuf);
impl Drop for Checkout {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "clones the committed repository and runs locked Cargo and Make on ten independent roots"]
fn full_peer_checkout() {
    #[derive(Deserialize)]
    struct Index {
        workspaces: Vec<String>,
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(4)
        .unwrap();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = std::env::temp_dir().join(format!("forge-peer-{}-{nonce}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let checkout = Checkout(scratch);
    let clone = checkout.0.join("repo");
    checked(
        Command::new("git")
            .arg("clone")
            .arg("--quiet")
            .arg("--no-hardlinks")
            .arg(repo)
            .arg(&clone),
    );
    // A working branch or detached HEAD may differ from the repository's advertised branch.
    let sha = checked(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "HEAD"]),
    );
    checked(Command::new("git").arg("-C").arg(&clone).args([
        "checkout",
        "--quiet",
        "--detach",
        sha.trim(),
    ]));

    let root = clone.join("src/rust");
    let index: Index =
        serde_yaml_ng::from_slice(&fs::read(root.join("workspaces.yaml")).unwrap()).unwrap();
    assert!(!root.join("Cargo.toml").exists() && !root.join("Cargo.lock").exists());
    assert_eq!(index.workspaces.len(), 10);
    let mut members = BTreeSet::new();
    for set in &index.workspaces {
        let dir = root.join(set);
        assert!(dir.join("Cargo.lock").is_file());
        let mut cargo = Command::new(env!("CARGO"));
        cargo.current_dir(&dir).args([
            "metadata",
            "--format-version",
            "1",
            "--offline",
            "--all-features",
            "--locked",
        ]);
        let meta: serde_json::Value = serde_json::from_str(&checked(&mut cargo)).unwrap();
        assert_eq!(Path::new(meta["workspace_root"].as_str().unwrap()), dir);
        let owned = meta["workspace_members"].as_array().unwrap();
        assert!(owned.len() >= 2, "{set} must own at least two packages");
        for id in owned {
            assert!(
                members.insert(id.as_str().unwrap().to_owned()),
                "duplicate owner for {id}"
            );
        }
    }
    assert_eq!(members.len(), 31);
    let make = |args: &[&str]| {
        let mut command = Command::new("make");
        command
            .current_dir(&clone)
            .env("CARGO_TARGET_DIR", checkout.0.join("target"))
            .args(args);
        command
    };
    checked(&mut make(&["check-workspaces", "check-cargo-locks"]));
    checked(&mut make(&["check", "SET=kernel", "PACKAGE=forge-core"]));
    for (set, message) in [
        ("ui", "does not belong"),
        ("../kernel", "unknown shipping workspace"),
    ] {
        let result = make(&["check", &format!("SET={set}"), "PACKAGE=forge-core"])
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains(message));
    }
}
