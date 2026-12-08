//! Offline dependency-check tests over scripted process responses.

use super::super::check::{validate_profile, verify_wasm_delta, PORTABLE_WEB_PACKAGES};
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
            "features": {
                "default": [],
                "jobs": [],
                "terminal-jenkins": ["jenkins"],
                "durable-jobs": ["dep:forge-jobs", "dep:ctrlc", "dep:nix"]
            },
            "dependencies": [local_dep(rust_root, "forge-ci-common", true)],
            "targets": [{ "name": "forge-local", "kind": ["lib"] }],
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
    let portal = pkgs.get_mut("forge-portal-web").unwrap();
    portal["dependencies"] = json!([
        local_dep(rust_root, "forge-core", true),
        { "name": "sha2", "kind": null, "source": "registry+https://crates.io", "optional": true },
    ]);
    for (feature, package, runtime) in [
        ("studio-mount", "forge-studio", vec!["relay"]),
        ("playtest-mount", "forge-playtest-web", vec![]),
    ] {
        portal["features"][feature] = json!(["host", format!("dep:{package}")]);
        for (kind, features) in [(None, runtime), (Some("build"), vec!["build-assets"])] {
            let mut dep = local_dep(rust_root, package, true);
            dep["kind"] = json!(kind);
            dep["features"] = json!(features);
            portal["dependencies"].as_array_mut().unwrap().push(dep);
        }
    }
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
        let mut lines = BTreeSet::from([profile.package.to_owned()]);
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

    for &pkg in PORTABLE_WEB_PACKAGES {
        for _ in 0..2 {
            proc.push_response(0, pkg.as_bytes(), b"");
        }
    }
    proc.push_response(0, b"forge-playtest-web", b"");
    let mut wasm_tree = vec!["forge-playtest-web"];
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
    assert!(report
        .messages
        .iter()
        .any(|s| s.contains("40 independently resolved consumer profiles")));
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

    let mut terminal_jenkins = base;
    terminal_jenkins.get_mut("forge-local").unwrap()["features"]["terminal-jenkins"] = json!([]);
    assert!(validate_packages(&terminal_jenkins, root).is_err());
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

    // Update every direct consumer to the new manifest location.
    nested.get_mut("forge-template").unwrap()["dependencies"][0]["path"] =
        json!(root.join("kernel/forge-core").to_string_lossy());
    if let Some(portal) = nested.get_mut("forge-portal-web") {
        portal["dependencies"][0]["path"] = json!(root.join("kernel/forge-core").to_string_lossy());
    }
    assert!(validate_packages(&nested, root).is_ok());

    // An invalid empty manifest_path fails closed.
    nested.get_mut("forge-core").unwrap()["manifest_path"] = json!("");
    assert!(validate_packages(&nested, root).is_err());
}

#[test]
fn wasm_delta_checks_both_targets_and_rejects_native_leakage() {
    let root = Path::new("/repo/src/rust");
    let proc = MemoryRepoProcess::default();
    for name in ["forge-studio", "forge-portal-web", "forge-ui-web"] {
        proc.push_response(0, name.as_bytes(), b"");
        proc.push_response(0, name.as_bytes(), b"");
        verify_wasm_delta(&proc, root, name, &[]).unwrap();
    }
    let wasm = ["forge-playtest-web", "forge-game-engine", "sha2"].join("\n");
    for native in [
        "forge-playtest-web\nforge-game-engine",
        "forge-playtest-web\nunexpected",
    ] {
        proc.push_response(0, native.as_bytes(), b"");
        proc.push_response(0, wasm.as_bytes(), b"");
        assert!(verify_wasm_delta(
            &proc,
            root,
            "forge-playtest-web",
            &["forge-game-engine", "sha2"]
        )
        .is_err());
    }
}

#[test]
fn host_and_mount_profiles_reject_wider_runtime_ownership() {
    for (package, args, leaks) in [
        (
            "forge-web-host",
            &[][..],
            &["forge-ui", "forge-ui-web", "hyper", "tokio"][..],
        ),
        (
            "forge-studio",
            &["--features", "server"],
            &["forge-web-host"],
        ),
        (
            "forge-portal-web",
            &["--features", "host"],
            &["forge-template", "forge-playtest-web"],
        ),
        (
            "forge-portal-web",
            &["--features", "host,playtest-mount"],
            &["forge-template", "forge-studio"],
        ),
    ] {
        let profile = CONSUMER_PROFILES
            .iter()
            .find(|p| p.package == package && p.extra_args == args)
            .unwrap();
        let mut runtime = BTreeSet::from([package.to_owned()]);
        for check in profile.checks {
            if !matches!(check.kind, ProfileCheckKind::ForbidAny) {
                runtime.extend(check.crates.iter().map(|s| (*s).to_owned()));
            }
        }
        validate_profile(profile, &runtime).unwrap();
        for leak in leaks {
            runtime.insert((*leak).into());
            let err = validate_profile(profile, &runtime).unwrap_err().to_string();
            assert!(err.contains(leak), "{package} {args:?}: {err}");
            runtime.remove(*leak);
        }
    }
}

#[test]
fn dev_only_edges_require_the_approved_kind_and_direction() {
    let root = Path::new("/repo/src/rust");
    let mut packages = valid_packages(root);
    let mut dep = local_dep(root, "forge-scene", false);
    dep["kind"] = json!("dev");
    packages.get_mut("forge-ci").unwrap()["dependencies"]
        .as_array_mut()
        .unwrap()
        .push(dep);
    validate_packages(&packages, root).unwrap();
    packages.get_mut("forge-ci").unwrap()["dependencies"][0]["kind"] = Value::Null;
    let err = validate_packages(&packages, root).unwrap_err().to_string();
    assert!(err.contains("forge-ci -> forge-scene (normal)"), "{err}");
    packages.get_mut("forge-ci").unwrap()["dependencies"][0]["kind"] = json!("dev");
    let mut reverse = local_dep(root, "forge-ci", false);
    reverse["kind"] = json!("dev");
    packages.get_mut("forge-scene").unwrap()["dependencies"]
        .as_array_mut()
        .unwrap()
        .push(reverse);
    let err = validate_packages(&packages, root).unwrap_err().to_string();
    assert!(err.contains("forge-scene -> forge-ci (dev)"), "{err}");
}
