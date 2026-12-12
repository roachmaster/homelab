//! Static contract for the sole Deployment restart Role and the owned-PVC boot path.

use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

fn contains_hex40(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut run = 0usize;
    for &byte in bytes {
        if byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) {
            run += 1;
            if run >= 40 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

#[test]
fn orchestrator_holds_the_only_deployment_restart_role() {
    let k8s = repo_root().join("src/resources/deploy/k8s");
    let orchestrator =
        fs::read_to_string(k8s.join("charts/forge-runtime/templates/release-orchestrator.yaml"))
            .unwrap();
    assert!(orchestrator.contains("apiGroups: [\"apps\"]"));
    assert!(orchestrator.contains("resources: [\"deployments\"]"));
    assert!(orchestrator.contains("verbs: [\"get\", \"patch\", \"watch\"]"));
    assert!(!orchestrator.contains("resources: [\"pods\"]"));
    assert!(orchestrator.contains("automountServiceAccountToken: true"));
    assert!(
        orchestrator.contains("contains \"/opt/homelab-forge/releases\" $hostRoot"),
        "the orchestrator must reject the legacy release tree as an owned root"
    );
    assert!(
        !orchestrator.contains("path: /opt/homelab-forge/releases"),
        "the orchestrator must not mount the legacy release tree"
    );

    let mut restart_roles = Vec::new();
    for entry in walk(&k8s.join("charts")) {
        let text = fs::read_to_string(&entry).unwrap_or_default();
        if text.contains("resources: [\"deployments\"]")
            && text.contains("verbs:")
            && text.contains("patch")
        {
            restart_roles.push(entry);
        }
    }
    assert_eq!(
        restart_roles.len(),
        1,
        "deployment restart RBAC must stay on forge-release-orchestrator: {restart_roles:?}"
    );
    assert!(restart_roles[0].ends_with("release-orchestrator.yaml"));
}

#[test]
fn mission_control_runtime_overlays_drop_legacy_release_mounts_and_commit_shas() {
    let root = repo_root();
    let runtime = fs::read_to_string(
        root.join("src/resources/deploy/k8s/charts/forge-runtime/templates/runtime.yaml"),
    )
    .unwrap();
    assert!(!runtime.contains("/opt/homelab-forge/releases"));
    assert!(runtime.contains("stage-owned-release"));
    assert!(runtime.contains("/owned/latest/bin/"));
    assert!(!contains_hex40(&runtime));

    let env = root.join("src/resources/deploy/k8s/environments/mission-control");
    for entry in fs::read_dir(&env).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("yaml") {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy();
        if !name.starts_with("forge-") {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("/opt/homelab-forge/releases"),
            "{} still mounts a legacy release directory",
            path.display()
        );
        assert!(
            !contains_hex40(&text),
            "{} still hardcodes a 40-hex commit",
            path.display()
        );
    }
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}
