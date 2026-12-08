//! Rehearse a committed shipping checkout with the real manifests, lockfiles and Cargo.
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

type LockIdentity = (String, String, Option<String>, Option<String>);

fn lock_identities(path: &Path) -> BTreeSet<LockIdentity> {
    #[derive(Deserialize)]
    struct Lock {
        package: Vec<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        name: String,
        version: String,
        source: Option<String>,
        checksum: Option<String>,
    }
    let lock: Lock = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    lock.package
        .into_iter()
        .map(|p| (p.name, p.version, p.source, p.checksum))
        .collect()
}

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

fn materialize_peers(root: &Path, sets: &[String]) -> BTreeSet<LockIdentity> {
    let manifest = root.join("Cargo.toml");
    let lock = root.join("Cargo.lock");
    let original: toml::Table = toml::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
    let expected = lock_identities(&lock);
    let mut owners = BTreeMap::<&str, Vec<toml::Value>>::new();
    for path in original["workspace"]["members"].as_array().unwrap() {
        let (set, member) = path.as_str().unwrap().split_once('/').unwrap();
        assert!(sets.iter().any(|name| name == set));
        owners.entry(set).or_default().push(member.into());
    }
    for set in sets {
        let dir = root.join(set);
        let mut peer = original.clone();
        peer["workspace"]["members"] = toml::Value::Array(owners.remove(set.as_str()).unwrap());
        for (_, dep) in peer["workspace"]["dependencies"]
            .as_table_mut()
            .unwrap()
            .iter_mut()
        {
            if let Some(path) = dep.get_mut("path") {
                *path = format!("../{}", path.as_str().unwrap()).into();
            }
        }
        fs::write(dir.join("Cargo.toml"), toml::to_string(&peer).unwrap()).unwrap();
        fs::copy(&lock, dir.join("Cargo.lock")).unwrap();
    }
    fs::remove_file(manifest).unwrap();
    fs::remove_file(lock).unwrap();
    expected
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
    let single = root.join("Cargo.toml").exists();
    let expected = if single {
        materialize_peers(&root, &index.workspaces)
    } else {
        assert!(!root.join("Cargo.lock").exists());
        index
            .workspaces
            .iter()
            .flat_map(|set| lock_identities(&root.join(set).join("Cargo.lock")))
            .collect()
    };
    let mut actual = BTreeSet::new();
    for set in &index.workspaces {
        let dir = root.join(set);
        // A seeded lock needs one pruning pass. Committed peer locks are always locked.
        for &locked in if single { &[false, true][..] } else { &[true] } {
            let mut cargo = Command::new(env!("CARGO"));
            cargo.current_dir(&dir).args([
                "metadata",
                "--format-version",
                "1",
                "--offline",
                "--all-features",
            ]);
            if locked {
                cargo.arg("--locked");
            }
            let meta: serde_json::Value = serde_json::from_str(&checked(&mut cargo)).unwrap();
            assert_eq!(Path::new(meta["workspace_root"].as_str().unwrap()), dir);
        }
        actual.extend(lock_identities(&dir.join("Cargo.lock")));
    }
    assert_eq!(actual, expected);
    for target in ["check-workspaces", "check"] {
        checked(
            Command::new("make")
                .current_dir(&clone)
                .env("CARGO_TARGET_DIR", checkout.0.join("target"))
                .args([target, "PACKAGE=forge-core"]),
        );
    }
}
