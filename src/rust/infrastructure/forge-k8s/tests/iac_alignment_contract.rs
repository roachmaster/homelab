//! Static and Helm-rendered contract checks verifying that declarative Mission Control IaC
//! uses tag-identified `localhost/forge-base`, tracks `forge-mac-egress`, retires swept
//! native-CI overlays/retention CronJobs, and marks pre-K3s host setup as superseded.

use forge_clients::process::{boot::Config as ProcessConfig, ProcessService, SystemProcessClient};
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
use std::{collections::BTreeMap, fs, path::PathBuf, sync::Arc};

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

#[test]
#[ignore = "requires helm binary installed on host"]
fn helm_renders_tag_identified_mission_control_declarations_and_rejects_foreign_latest() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));

    for (release, namespace, chart, env_file) in [
        (
            "forge-mac-egress",
            "mac-egress",
            "forge-mac-egress",
            "forge-mac-egress.yaml",
        ),
        (
            "forge-portal",
            "mission-control",
            "forge-runtime",
            "forge-portal.yaml",
        ),
        (
            "forge-mcp",
            "mission-control",
            "forge-runtime",
            "forge-mcp.yaml",
        ),
        (
            "forge-source-agent",
            "mission-control",
            "forge-runtime",
            "forge-source-agent.yaml",
        ),
        (
            "forge-pg-proxy",
            "database",
            "forge-runtime",
            "forge-pg-proxy.yaml",
        ),
        (
            "forge-agy-proxy-smoke",
            "cicd",
            "forge-runtime",
            "forge-agy-proxy-smoke.yaml",
        ),
        (
            "forge-workspace-supervisor",
            "cicd",
            "forge-runtime",
            "forge-workspace-supervisor.yaml",
        ),
        (
            "forge-github-observer",
            "cicd",
            "forge-runtime",
            "forge-github-observer.yaml",
        ),
        (
            "forge-github-ingress",
            "cicd",
            "forge-runtime",
            "forge-github-ingress.yaml",
        ),
        (
            "forge-codex-workbench",
            "cicd",
            "forge-agent-workbench",
            "forge-codex-workbench.yaml",
        ),
        (
            "forge-muse-workbench",
            "cicd",
            "forge-agent-workbench",
            "forge-muse-workbench.yaml",
        ),
        (
            "forge-pod-gc",
            "cicd",
            "forge-pod-gc",
            "forge-pod-gc.yaml",
        ),
        (
            "forge-host-firewall",
            "mission-control",
            "forge-host-firewall",
            "forge-host-firewall.yaml",
        ),
    ] {
        let out = render
            .run(HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: chart.into(),
                values_files: vec![k8s_root.join("environments/mission-control").join(env_file)],
                set_values: BTreeMap::new(),
                set_string_values: BTreeMap::new(),
            })
            .unwrap_or_else(|e| panic!("failed to render {release}: {e}"));
        let docs = parse_rendered_documents(&out.manifest_yaml).unwrap();
        assert!(!docs.is_empty(), "{release} rendered zero documents");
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
