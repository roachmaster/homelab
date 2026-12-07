//! Offline dependency-check tests over scripted process responses.

use super::super::check::{
    playtest_wasm_rule, verify_wasm_expansion_rule, verify_zero_wasm_expansion_rules,
    ZERO_WASM_EXPANSION_RULES,
};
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

fn manifest_path_for(rust_root: &Path, rel_dir: &str) -> String {
    rust_root
        .join(rel_dir)
        .join("Cargo.toml")
        .to_string_lossy()
        .into_owned()
}

fn valid_packages(rust_root: &Path) -> BTreeMap<String, Value> {
    let mut pkgs = BTreeMap::new();
    for &name in WORKSPACE_MEMBERS {
        pkgs.insert(
            name.to_string(),
            json!({
                "name": name,
                "manifest_path": manifest_path_for(rust_root, name),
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
            "manifest_path": manifest_path_for(rust_root, "forge-ci-common"),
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
            "manifest_path": manifest_path_for(rust_root, "forge-local"),
            "features": { "default": [], "jobs": [] },
            "dependencies": [local_dep(rust_root, "forge-ci-common", true)],
            "targets": [{ "name": "forge-local", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-terminal".into(),
        json!({
            "name": "forge-terminal",
            "manifest_path": manifest_path_for(rust_root, "forge-terminal"),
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
            "manifest_path": manifest_path_for(rust_root, "forge-clients"),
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
            "manifest_path": manifest_path_for(rust_root, "forge-ide-web"),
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
            "manifest_path": manifest_path_for(rust_root, "forge-ide"),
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
            "manifest_path": manifest_path_for(rust_root, "forge-remote-https"),
            "features": { "default": [] },
            "dependencies": [local_dep(rust_root, "forge-ide", true)],
            "targets": [{ "name": "forge-remote-https", "kind": ["lib"] }],
        }),
    );
    pkgs.insert(
        "forge-template".into(),
        json!({
            "name": "forge-template",
            "manifest_path": manifest_path_for(rust_root, "forge-template"),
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

#[test]
pub(crate) fn validate_packages_resolves_nested_sub_compartment_manifest_paths() {
    let root = Path::new("/repo/src/rust");
    let mut nested = valid_packages(root);
    nested.get_mut("forge-core").unwrap()["manifest_path"] =
        json!(manifest_path_for(root, "kernel/forge-core"));

    // Pointing to the old flat path must fail once manifest_path is under kernel/.
    assert!(validate_packages(&nested, root).is_err());

    // Updating forge-template's local dependency path to match kernel/forge-core passes.
    nested.get_mut("forge-template").unwrap()["dependencies"][0]["path"] =
        json!(root.join("kernel/forge-core").to_string_lossy());
    assert!(validate_packages(&nested, root).is_ok());

    // An invalid empty manifest_path fails closed.
    nested.get_mut("forge-core").unwrap()["manifest_path"] = json!("");
    assert!(validate_packages(&nested, root).is_err());
}

#[test]
pub(crate) fn zero_wasm_expansion_rules_skip_absent_and_native_and_enforce_present_web_crates() {
    let root = Path::new("/repo/src/rust");

    // Current workspace metadata: forge-ui-web/forge-portal-web/forge-studio-web absent,
    // forge-studio is a native lib (not cdylib) -> zero cargo tree calls.
    let base = valid_packages(root);
    let proc_skip = MemoryRepoProcess::default();
    verify_zero_wasm_expansion_rules(&proc_skip, root, &base, ZERO_WASM_EXPANSION_RULES).unwrap();
    assert_eq!(proc_skip.call_count(), 0);

    // When forge-ui-web, forge-portal-web, and cdylib forge-studio are present,
    // identical native and wasm32 trees pass.
    let mut with_web = base.clone();
    for pkg in ["forge-ui-web", "forge-portal-web"] {
        with_web.insert(
            pkg.into(),
            json!({
                "name": pkg,
                "targets": [{ "name": pkg, "kind": ["cdylib"], "crate_types": ["rlib", "cdylib"] }],
            }),
        );
    }
    with_web.insert(
        "forge-studio".into(),
        json!({
            "name": "forge-studio",
            "targets": [{ "name": "forge-studio", "kind": ["cdylib"], "crate_types": ["rlib", "cdylib"] }],
        }),
    );

    let proc_ok = MemoryRepoProcess::default();
    for pkg in ["forge-ui-web", "forge-portal-web", "forge-studio"] {
        let tree = format!("{pkg}\nserde\n");
        proc_ok.push_response(0, tree.as_bytes(), b"");
        proc_ok.push_response(0, tree.as_bytes(), b"");
    }
    verify_zero_wasm_expansion_rules(&proc_ok, root, &with_web, ZERO_WASM_EXPANSION_RULES).unwrap();
    assert_eq!(proc_ok.call_count(), 6);

    // Any extra crate in the wasm32 tree is rejected.
    let proc_bad = MemoryRepoProcess::default();
    proc_bad.push_response(0, b"forge-ui-web\nserde\n", b"");
    proc_bad.push_response(0, b"forge-ui-web\nserde\nsha2\n", b"");
    let err =
        verify_zero_wasm_expansion_rules(&proc_bad, root, &with_web, ZERO_WASM_EXPANSION_RULES)
            .unwrap_err();
    assert!(err.to_string().contains("forge-ui-web"), "got: {err}");
}

#[test]
pub(crate) fn playtest_wasm_delta_rule_prefers_forge_playtest_web_and_enforces_exact_delta() {
    let root = Path::new("/repo/src/rust");

    // Before Wave 1 extraction, falls back to forge-ide-web.
    let base = valid_packages(root);
    let legacy = playtest_wasm_rule(&base).expect("legacy fallback rule");
    assert_eq!(legacy.package, "forge-ide-web");

    // Once forge-playtest-web exists, the delta check moves onto forge-playtest-web.
    let mut with_playtest = base.clone();
    with_playtest.insert(
        "forge-playtest-web".into(),
        json!({
            "name": "forge-playtest-web",
            "targets": [{ "name": "forge-playtest-web", "kind": ["cdylib"], "crate_types": ["rlib", "cdylib"] }],
        }),
    );
    let rule = playtest_wasm_rule(&with_playtest).expect("playtest rule");
    assert_eq!(rule.package, "forge-playtest-web");

    // Exact WASM_PLAYTEST_PROFILE delta passes.
    let proc_ok = MemoryRepoProcess::default();
    proc_ok.push_response(0, b"forge-playtest-web\n", b"");
    let mut wasm_tree = vec!["forge-playtest-web"];
    wasm_tree.extend_from_slice(WASM_PLAYTEST_PROFILE);
    proc_ok.push_response(0, wasm_tree.join("\n").as_bytes(), b"");
    verify_wasm_expansion_rule(&proc_ok, root, &with_playtest, rule).unwrap();

    // Native leak of forge-game-runtime fails.
    let proc_leak = MemoryRepoProcess::default();
    proc_leak.push_response(0, b"forge-playtest-web\nforge-game-runtime\n", b"");
    proc_leak.push_response(0, wasm_tree.join("\n").as_bytes(), b"");
    assert!(verify_wasm_expansion_rule(&proc_leak, root, &with_playtest, rule).is_err());

    // Unexpected extra WASM crate fails.
    let proc_extra = MemoryRepoProcess::default();
    proc_extra.push_response(0, b"forge-playtest-web\n", b"");
    let mut extra_wasm = wasm_tree;
    extra_wasm.push("unexpected-crate");
    proc_extra.push_response(0, extra_wasm.join("\n").as_bytes(), b"");
    assert!(verify_wasm_expansion_rule(&proc_extra, root, &with_playtest, rule).is_err());

    // Neither crate present skips gracefully.
    let mut neither = base;
    neither.remove("forge-ide-web");
    assert!(playtest_wasm_rule(&neither).is_none());
}
