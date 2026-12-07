//! Offline dependency-check tests over scripted process responses.

use super::super::policy::{
    ProfileCheckKind, CONSUMER_PROFILES, LOCAL_FEATURE_PROFILES, WASM_PLAYTEST_PROFILE,
    WORKSPACE_MEMBERS,
};
use super::super::{check_dependencies, validate_packages};
use crate::boot::memory::MemoryRepoProcess;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn local_dep(rust_root: &Path, name: &str, optional: bool) -> Value {
    json!({
        "name": name,
        "kind": null,
        "path": rust_root.join(name).to_string_lossy(),
        "optional": optional,
    })
}

fn valid_packages(rust_root: &Path) -> BTreeMap<String, Value> {
    let mut pkgs = BTreeMap::new();
    for &name in WORKSPACE_MEMBERS {
        pkgs.insert(
            name.to_string(),
            json!({
                "name": name,
                "dependencies": [],
                "features": { "default": [] },
                "targets": [{ "name": name, "kind": ["lib"] }],
            }),
        );
    }
    pkgs.insert(
        "forge-ci-common".into(),
        json!({
            "name": "forge-ci-common",
            "features": { "default": [] },
            "dependencies": [
                { "name": "ureq", "kind": null, "source": "registry+https://crates.io", "optional": true },
                local_dep(rust_root, "forge-clients", true),
            ],
            "targets": [{ "name": "forge-ci-common", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-local".into(),
        json!({
            "name": "forge-local",
            "features": { "default": [], "jobs": [] },
            "dependencies": [local_dep(rust_root, "forge-ci-common", true)],
            "targets": [{ "name": "forge-local", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-terminal".into(),
        json!({
            "name": "forge-terminal",
            "features": {
                "default": [],
                "durable-jobs": ["dep:forge-jobs", "dep:ctrlc", "dep:nix"],
                "jobs": ["forge-local/jobs"]
            },
            "dependencies": [
                local_dep(rust_root, "forge-local", false),
                local_dep(rust_root, "forge-ci-common", true),
            ],
            "targets": [{ "name": "forge-terminal", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-clients".into(),
        json!({
            "name": "forge-clients",
            "features": { "default": [] },
            "dependencies": [
                { "name": "nix", "kind": null, "source": "registry+https://crates.io", "optional": true },
            ],
            "targets": [{ "name": "forge-clients", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-ide-web".into(),
        json!({
            "name": "forge-ide-web",
            "features": { "default": [] },
            "dependencies": [
                local_dep(rust_root, "forge-template", true),
                { "name": "sha2", "kind": null, "target": "cfg(target_arch = \"wasm32\")", "source": "registry+https://crates.io", "optional": false },
                { "name": "forge-game-runtime", "kind": null, "target": "cfg(target_arch = \"wasm32\")", "path": rust_root.join("forge-game-runtime").to_string_lossy(), "optional": true },
            ],
            "targets": [{ "name": "forge-ide-web", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-ide".into(),
        json!({
            "name": "forge-ide",
            "features": { "default": [], "cli": [] },
            "dependencies": [
                { "name": "serde_yaml_ng", "kind": null, "source": "registry+https://crates.io", "optional": true },
                local_dep(rust_root, "forge-remote", true),
            ],
            "targets": [
                { "name": "forge-ide", "kind": ["lib"] },
                { "name": "forge-ide", "kind": ["bin"], "required-features": ["cli"] },
            ],
        }),
    );
    pkgs.insert(
        "forge-remote-https".into(),
        json!({
            "name": "forge-remote-https",
            "features": { "default": [] },
            "dependencies": [local_dep(rust_root, "forge-ide", true)],
            "targets": [{ "name": "forge-remote-https", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-template".into(),
        json!({
            "name": "forge-template",
            "features": { "default": [], "cli": [] },
            "dependencies": [local_dep(rust_root, "forge-core", false)],
            "targets": [
                { "name": "forge-template", "kind": ["lib"] },
                { "name": "forge-template", "kind": ["bin"], "required-features": ["cli"] },
            ],
        }),
    );
    pkgs
}

#[test]
pub(crate) fn empty_packages_fail_as_vacuous_scan() {
    let proc = MemoryRepoProcess::default();
    proc.push_response(0, br#"{"packages":[]}"#, b"");
    let err = check_dependencies(&proc, Path::new("/empty")).unwrap_err();
    assert!(err.to_string().contains("vacuous scan"), "got: {err}");
}

#[test]
pub(crate) fn full_check_dependencies_passes_with_scripted_trees() {
    let root = Path::new("/repo/src/rust");
    let pkgs = valid_packages(root);
    let meta = json!({ "packages": pkgs.values().cloned().collect::<Vec<_>>() }).to_string();

    let proc = MemoryRepoProcess::default();
    proc.push_response(0, meta.as_bytes(), b"");

    for profile in CONSUMER_PROFILES {
        let mut lines: BTreeSet<String> = BTreeSet::new();
        for check in profile.checks {
            if matches!(
                check.kind,
                ProfileCheckKind::Exact
                    | ProfileCheckKind::ExactForgeSubset
                    | ProfileCheckKind::RequireAll
            ) {
                lines.extend(check.crates.iter().map(|s| (*s).to_string()));
            }
        }
        let body = lines.into_iter().collect::<Vec<_>>().join("\n");
        proc.push_response(0, body.as_bytes(), b"");
    }

    proc.push_response(0, b"forge-ide-ui\n", b"");
    proc.push_response(0, b"forge-ide-web\n", b"");
    let mut wasm_tree = vec!["forge-ide-web"];
    wasm_tree.extend_from_slice(WASM_PLAYTEST_PROFILE);
    proc.push_response(0, wasm_tree.join("\n").as_bytes(), b"");
    proc.push_response(0, b"forge-clients feature \"node\"\n", b"");
    for (_extra, expected) in LOCAL_FEATURE_PROFILES {
        let line = format!("forge-local |{}", expected.join(","));
        proc.push_response(0, line.as_bytes(), b"");
    }

    let report = check_dependencies(&proc, root).unwrap();
    assert_eq!(report.workspace_packages, WORKSPACE_MEMBERS.len());
    assert!(report.negative_fixtures_rejected > 10);
    assert_eq!(report.messages.len(), 6);
}

#[test]
pub(crate) fn validate_packages_catches_cycles_and_feature_leaks() {
    let root = Path::new("/repo/src/rust");
    let base = valid_packages(root);
    assert!(validate_packages(&base, root).is_ok());

    let mut bad_member = base.clone();
    bad_member.remove("forge-core");
    assert!(validate_packages(&bad_member, root).is_err());

    let mut bad_ext = base.clone();
    bad_ext.get_mut("forge-core").unwrap()["dependencies"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name": "syn", "kind": null, "path": "/tmp/syn", "source": "path+file:///tmp/syn", "optional": false
        }));
    assert!(validate_packages(&bad_ext, root).is_err());

    let mut jenkins_default = base.clone();
    jenkins_default.get_mut("forge-ci-common").unwrap()["features"]["default"] = json!(["http"]);
    assert!(validate_packages(&jenkins_default, root).is_err());

    let mut clients_default = base.clone();
    clients_default.get_mut("forge-clients").unwrap()["features"]["default"] = json!(["fs"]);
    assert!(validate_packages(&clients_default, root).is_err());

    let mut local_jobs = base.clone();
    local_jobs.get_mut("forge-local").unwrap()["features"]["jobs"] = json!(["forge-jobs"]);
    assert!(validate_packages(&local_jobs, root).is_err());

    let mut term_jobs = base;
    term_jobs.get_mut("forge-terminal").unwrap()["features"]["jobs"] = json!(["bad"]);
    assert!(validate_packages(&term_jobs, root).is_err());
}

#[test]
pub(crate) fn run_cargo_reports_nonzero_exit_and_bad_json() {
    let proc = MemoryRepoProcess::default();
    proc.push_response(2, b"", b"boom");
    let err = check_dependencies(&proc, Path::new("/r")).unwrap_err();
    assert!(err.to_string().contains("failed (exit 2)"));

    proc.push_response(0, b"not-json", b"");
    let err = check_dependencies(&proc, Path::new("/r")).unwrap_err();
    assert!(err.to_string().contains("cargo metadata JSON"));
}
