//! Static and Helm-rendered contract checks verifying that declarative Mission Control IaC
//! uses tag-identified `localhost/forge-base`, tracks `forge-mac-egress`, retires swept
//! native-CI overlays/retention CronJobs, and marks pre-K3s host setup as superseded.

use forge_clients::process::{
    boot::Config as ProcessConfig, EnvPolicy, ProcessService, SystemProcessClient,
};
use forge_core::task::Task;
use forge_k8s::{
    base_image::is_valid_forge_base_ref,
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

const CANONICAL_BASE_TAG: &str = "localhost/forge-base:latest";
const PRUNED_PRE_CONVERGENCE_DIGEST: &str =
    "a64a88e5e85cb7814eb47d29834e66c414ed5d2da88c10ef288661916c0c6050";

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

#[test]
fn mission_control_iac_uses_tag_identity_tracks_mac_egress_and_retires_swept_ci_manifests() {
    let root = repo_root();
    let k8s_root = root.join("src/resources/deploy/k8s");
    let env_dir = k8s_root.join("environments/mission-control");

    for retired in [
        k8s_root.join("charts/forge-ci-log-retention"),
        env_dir.join("forge-ci-log-retention.yaml"),
        env_dir.join("forge-ci-native.yaml"),
        env_dir.join("forge-ci-preview.yaml"),
    ] {
        assert!(
            !retired.exists(),
            "retired manifest must not reappear: {}",
            retired.display()
        );
    }
    for kept_policy in [
        "charts/forge-native-ci/files/peer-policy.sha256",
        "charts/forge-native-ci/files/peer-policy-cutover.sha256",
    ] {
        assert!(
            k8s_root.join(kept_policy).is_file(),
            "missing required policy checksum fixture {kept_policy}"
        );
    }

    let mac_egress_raw = fs::read_to_string(env_dir.join("forge-mac-egress.yaml")).unwrap();
    let mac_egress: serde_yaml_ng::Value = serde_yaml_ng::from_str(&mac_egress_raw).unwrap();
    assert_eq!(mac_egress["namespace"], "mac-egress");
    assert_eq!(mac_egress["nodeName"], "mac-mini");
    assert_eq!(mac_egress["repos"], "homelab,software-rf");
    assert_eq!(mac_egress["automountServiceAccountToken"], false);
    assert_eq!(mac_egress["readOnlyRootFilesystem"], true);

    for entry in fs::read_dir(&env_dir).unwrap() {
        let path = entry.unwrap().path();
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("yaml"));
        let raw = fs::read_to_string(&path).unwrap();
        let without_canonical = raw.replace("localhost/forge-base:latest", "");
        assert!(
            !without_canonical.contains(":latest"),
            "{} uses :latest outside localhost/forge-base:latest",
            path.display()
        );
        assert!(
            !raw.contains(PRUNED_PRE_CONVERGENCE_DIGEST),
            "{} still pins pruned pre-convergence digest",
            path.display()
        );
        assert!(
            !raw.contains("/mnt/data/forge-homelab") && !raw.contains("/mnt/data/homelab-build"),
            "{} references swept /mnt/data host trees",
            path.display()
        );
        let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
        assert!(
            parsed.is_mapping(),
            "{} must be a YAML mapping",
            path.display()
        );
    }

    let runtime_values_raw =
        fs::read_to_string(k8s_root.join("charts/forge-runtime/values.yaml")).unwrap();
    let runtime_values: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&runtime_values_raw).unwrap();
    assert_eq!(
        runtime_values["proxyInfrastructure"]["image"].as_str(),
        Some(CANONICAL_BASE_TAG)
    );
    for env_file in [
        "forge-portal.yaml",
        "forge-mcp.yaml",
        "forge-source-agent.yaml",
        "forge-pg-proxy.yaml",
        "forge-ci.yaml",
        "forge-github-observer.yaml",
        "forge-github-ingress.yaml",
        "forge-cargo-target-gc.yaml",
        "forge-pod-gc.yaml",
        "forge-image-gc.yaml",
        "forge-host-firewall.yaml",
        "forge-agy-coverage.yaml",
        "forge-codex-coverage.yaml",
        "forge-grok-coverage.yaml",
        "forge-codex-workbench.yaml",
        "forge-muse-workbench.yaml",
    ] {
        let env_raw = fs::read_to_string(env_dir.join(env_file)).unwrap();
        let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(&env_raw).unwrap();
        let img = doc["image"].as_str().expect("missing image field");
        assert!(
            is_valid_forge_base_ref(img),
            "{env_file} invalid image {img}"
        );
        assert_eq!(
            img, CANONICAL_BASE_TAG,
            "{env_file} drifted from canonical base tag"
        );
    }

    let legacy_readme =
        fs::read_to_string(root.join("src/resources/deploy/mission-control/README.md")).unwrap();
    assert!(legacy_readme.contains("Superseded"));
    assert!(legacy_readme.contains("../k8s/README.md"));
}

fn overlay_files(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("read overlays at {}: {error}", directory.display()))
    {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(overlay_files(&path));
        } else if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("yaml" | "yml")
        ) {
            files.push(path);
        }
    }
    files.sort();
    files
}

fn reject_placeholder_release(path: &Path, yaml: &str, root: &Path, process: &ProcessService) {
    for legacy in [
        "/opt/homelab-forge/releases/",
        "/opt/homelab-forge/mcp/releases/",
    ] {
        assert!(
            !yaml.contains(legacy),
            "{} includes legacy release path {legacy}",
            path.display()
        );
    }
    let commits: BTreeSet<_> = yaml
        .split(|ch: char| !ch.is_ascii_hexdigit())
        .filter(|token| token.len() == 40)
        .collect();
    for commit in commits {
        let object = process
            .call("git")
            .cwd(root)
            .env(EnvPolicy::InheritWith(
                [("GIT_NO_LAZY_FETCH".into(), "1".into())].into(),
            ))
            .args(["cat-file", "-t", commit])
            .execute()
            .expect("Git is required to verify rendered release commits");
        assert!(
            object.status.code_or_neg_signal() == 0 && object.stdout == b"commit\n",
            "{} includes placeholder or unknown commit {commit}: {}",
            path.display(),
            String::from_utf8_lossy(&object.stderr).trim(),
        );
    }
}

fn assert_rendered_overlay(
    render: &HelmTemplateTask<CliHelmClient>,
    k8s_root: &Path,
    path: &Path,
    root: &Path,
    process: &ProcessService,
) {
    let raw = fs::read_to_string(path).unwrap();
    let values: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
    let name = path.file_stem().unwrap().to_str().unwrap();
    let role = values["role"].as_str();
    // The launch-main declaration leaves the native CI release unbound.
    let owned_ci = name == "forge-ci" && !values["release"].is_null();
    if name == "forge-ci" {
        assert!(
            values["automountServiceAccountToken"].is_null()
                || values["automountServiceAccountToken"].as_bool() == Some(false),
            "forge-ci values must not enable service-account token automount"
        );
    }
    let mut release = name.to_owned();
    let mut set_string_values = BTreeMap::new();
    let chart = match name {
        // These declarations are consumed by jetstream-configure and postgres-sql.
        "forge-jetstream-streams" | "forge-release-ref-access" => {
            reject_placeholder_release(path, &raw, root, process);
            return;
        }
        // The upstream chart archive is fetched during deployment. Inspect its
        // tracked render and the site's values without requiring a network fetch.
        "postgres16" => {
            reject_placeholder_release(path, &raw, root, process);
            let rendered = k8s_root.join("charts/postgres-release/rendered.yaml");
            let manifest = fs::read_to_string(&rendered).unwrap();
            reject_placeholder_release(&rendered, &manifest, root, process);
            assert!(!parse_rendered_documents(&manifest).unwrap().is_empty());
            return;
        }
        "forge-base" => {
            release = "forge-base-smoke".into();
            "forge-base-smoke"
        }
        "mcp-postgres" => {
            release = "forge-mcp-postgres".into();
            "forge-mcp-postgres"
        }
        "forge-ci" if owned_ci => {
            release = "forge-ci-planner".into();
            "forge-runtime"
        }
        "forge-ci" => "forge-native-ci",
        _ if name.ends_with("-workbench") => "forge-agent-workbench",
        _ if name.ends_with("-coverage") => {
            let phase = values["phase"].as_str().expect("coverage phase");
            release = format!("{name}-{phase}-1");
            if values["scope"].as_str() == Some("workspace") && values["sourceRevision"].is_null() {
                // The deployment binds this input at launch.
                let head = process
                    .call("git")
                    .cwd(root)
                    .args(["rev-parse", "HEAD"])
                    .execute()
                    .expect("read fixture source revision");
                assert_eq!(head.status.code_or_neg_signal(), 0, "git rev-parse HEAD");
                let revision = String::from_utf8(head.stdout).unwrap();
                set_string_values.insert("sourceRevision".into(), revision.trim().into());
            }
            "forge-agent-coverage"
        }
        _ if role.is_some() => "forge-runtime",
        _ => name,
    };
    let namespace = match (role, name) {
        (Some("pg-proxy"), _) | (_, "mcp-postgres" | "postgres-manager") => "database",
        (Some("portal" | "mcp" | "source-agent"), _) | (_, "forge-host-firewall") => {
            "mission-control"
        }
        (_, "forge-mac-egress") => "mac-egress",
        _ => "cicd",
    };

    let out = render.run(HelmTemplateInput {
        release,
        namespace: namespace.into(),
        chart_dir: chart.into(),
        values_files: vec![path.to_owned()],
        set_values: BTreeMap::new(),
        set_string_values,
    });
    if name == "forge-ci" && values["release"].is_null() {
        // Native CI needs an operator-supplied image and release binding.
        let error = out.err().expect("unbound native CI unexpectedly rendered");
        assert!(
            error
                .to_string()
                .contains("pin the native CI execution image"),
            "{error}"
        );
        reject_placeholder_release(path, &raw, root, process);
        return;
    }

    let out = out.unwrap_or_else(|e| {
        panic!(
            "failed to render {} (Helm is required): {e}",
            path.display()
        )
    });
    reject_placeholder_release(path, &out.manifest_yaml, root, process);
    reject_placeholder_release(path, &raw, root, process);
    let docs = parse_rendered_documents(&out.manifest_yaml).unwrap();
    assert!(
        !docs.is_empty(),
        "{} rendered zero documents",
        path.display()
    );
    if owned_ci {
        let deployment = docs
            .iter()
            .find(|doc| {
                doc["kind"] == "Deployment" && doc["metadata"]["name"] == "forge-ci-planner"
            })
            .expect("missing forge-ci-planner Deployment");
        let pod = &deployment["spec"]["template"]["spec"];
        assert_eq!(
            pod["automountServiceAccountToken"].as_bool(),
            Some(false),
            "forge-ci-planner must disable service-account token automount"
        );
        for field in ["containers", "initContainers"] {
            let containers = pod[field].as_sequence().expect("missing CI pod containers");
            assert!(!containers.is_empty(), "forge-ci-planner has empty {field}");
            for container in containers {
                assert_eq!(
                    container["image"].as_str(),
                    Some(CANONICAL_BASE_TAG),
                    "forge-ci-planner {field} image drifted for {:?}",
                    container["name"]
                );
            }
        }
    }
}

#[test]
fn helm_renders_tag_identified_mission_control_declarations_and_rejects_foreign_latest() {
    let root = repo_root();
    let k8s_root = root.join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process.clone()));

    let mut overlays = overlay_files(&k8s_root.join("environments/mission-control"));
    let overlays_root = k8s_root.join("overlays");
    if overlays_root.exists() {
        overlays.extend(overlay_files(&overlays_root));
    }
    assert!(!overlays.is_empty(), "no Mission Control overlays found");
    for path in overlays {
        assert_rendered_overlay(&render, &k8s_root, &path, &root, &process);
    }

    let canonical_latest = render.run(HelmTemplateInput {
        release: "forge-pg-proxy".into(),
        namespace: "database".into(),
        chart_dir: "forge-runtime".into(),
        values_files: vec![k8s_root.join("environments/mission-control/forge-pg-proxy.yaml")],
        set_values: BTreeMap::new(),
        set_string_values: [("image".into(), "localhost/forge-base:latest".into())].into(),
    });
    assert!(canonical_latest.is_ok());
    let foreign_latest = render.run(HelmTemplateInput {
        release: "forge-pg-proxy".into(),
        namespace: "database".into(),
        chart_dir: "forge-runtime".into(),
        values_files: vec![k8s_root.join("environments/mission-control/forge-pg-proxy.yaml")],
        set_values: BTreeMap::new(),
        set_string_values: [("image".into(), "docker.io/library/rust:latest".into())].into(),
    });
    assert!(foreign_latest.is_err());
    let digested = render.run(HelmTemplateInput {
        release: "forge-pg-proxy".into(),
        namespace: "database".into(),
        chart_dir: "forge-runtime".into(),
        values_files: vec![k8s_root.join("environments/mission-control/forge-pg-proxy.yaml")],
        set_values: BTreeMap::new(),
        set_string_values: [(
            "image".into(),
            format!("localhost/forge-base:latest@sha256:{}", "d".repeat(64)),
        )]
        .into(),
    });
    assert!(digested.is_err());
}
