//! Contract tests verifying that Mission Control declarative K8s overlays use explicit
//! version tags and labels (no `@sha256:` image digests, and `:latest` only on
//! `localhost/forge-base:latest`), while `charts/forge-runtime` treats `release.sha256`
//! and `portal.assetsManifestSha256` as optional.

use forge_clients::process::{boot::Config as ProcessConfig, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::Arc,
};

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

fn contains_hex64(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut run = 0usize;
    for &b in bytes {
        if b.is_ascii_digit() || (b'a'..=b'f').contains(&b) {
            run += 1;
            if run == 64 {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

#[test]
fn mission_control_environment_overlays_contain_zero_hardcoded_shas_and_zero_latest_tags() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let env_dir = k8s_root.join("environments/mission-control");

    let mut count = 0usize;
    for entry in fs::read_dir(&env_dir).expect("read mission-control dir") {
        let path = entry.expect("dir entry").path();
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("yaml"));
        count += 1;
        let raw = fs::read_to_string(&path).expect("read overlay yaml");
        let without_canonical = raw.replace("localhost/forge-base:latest", "");
        assert!(
            !without_canonical.contains(":latest"),
            "{} uses :latest outside localhost/forge-base:latest",
            path.display()
        );
        assert!(
            !raw.contains("@sha256:"),
            "{} must use version tags rather than hardcoded @sha256: image digests",
            path.display()
        );
        assert!(
            !contains_hex64(&raw),
            "{} still contains a hardcoded 64-hex SHA digest",
            path.display()
        );
    }
    assert!(count >= 20, "expected full Mission Control overlay set");

    for rel in [
        "charts/forge-mac-egress/values.yaml",
        "charts/forge-mcp-postgres/values.yaml",
        "charts/forge-hello/values.yaml",
        "charts/forge-agent-workbench/values.yaml",
        "charts/forge-pod-gc/values.yaml",
        "charts/forge-host-firewall/values.yaml",
        "charts/forge-rc-smoke/values.yaml",
        "charts/forge-rc-sql-smoke/values.yaml",
        "charts/forge-runtime/values.yaml",
        "examples/mcp-postgres-values.example.yaml",
    ] {
        let raw = fs::read_to_string(k8s_root.join(rel)).expect("read chart values");
        let without_canonical = raw.replace("localhost/forge-base:latest", "");
        assert!(
            !without_canonical.contains(":latest"),
            "{rel} uses :latest outside localhost/forge-base:latest"
        );
        assert!(
            !raw.contains("@sha256:"),
            "{rel} must not hardcode @sha256: image digests"
        );
    }
}

fn assert_pod_images_are_version_tagged(pod_spec: &Value, release: &str) {
    for group in ["initContainers", "containers"] {
        if let Some(list) = pod_spec.get(group).and_then(Value::as_array) {
            for c in list {
                let img = c["image"].as_str().expect("container image string");
                assert!(
                    !img.contains("@sha256:"),
                    "{release} container {} still uses @sha256: ({img})",
                    c["name"]
                );
                assert!(
                    img == "localhost/forge-base:latest" || !img.ends_with(":latest"),
                    "{release} container {} uses a non-forge-base :latest tag ({img})",
                    c["name"]
                );
                assert!(
                    img.contains(':'),
                    "{release} container {} missing version tag ({img})",
                    c["name"]
                );
            }
        }
    }
}

fn check_rendered_images(docs: &[Value], release: &str) {
    for doc in docs {
        match doc["kind"].as_str() {
            Some("Deployment" | "StatefulSet" | "Job") => {
                assert_pod_images_are_version_tagged(&doc["spec"]["template"]["spec"], release);
            }
            Some("CronJob") => {
                assert_pod_images_are_version_tagged(
                    &doc["spec"]["jobTemplate"]["spec"]["template"]["spec"],
                    release,
                );
            }
            _ => {}
        }
    }
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn helm_renders_tag_only_mission_control_releases_without_hardcoded_shas() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let env_dir = k8s_root.join("environments/mission-control");

    for (release, namespace, chart, files) in [
        (
            "forge-portal",
            "mission-control",
            "forge-runtime",
            vec![env_dir.join("forge-portal.yaml")],
        ),
        (
            "forge-mcp",
            "mission-control",
            "forge-runtime",
            vec![env_dir.join("forge-mcp.yaml")],
        ),
        (
            "forge-source-agent",
            "mission-control",
            "forge-runtime",
            vec![env_dir.join("forge-source-agent.yaml")],
        ),
        (
            "forge-pg-proxy",
            "database",
            "forge-runtime",
            vec![env_dir.join("forge-pg-proxy.yaml")],
        ),
        (
            "forge-jetstream",
            "cicd",
            "forge-jetstream",
            vec![env_dir.join("forge-jetstream.yaml")],
        ),
        (
            "forge-mac-egress",
            "mac-egress",
            "forge-mac-egress",
            vec![env_dir.join("forge-mac-egress.yaml")],
        ),
        (
            "forge-pod-gc",
            "cicd",
            "forge-pod-gc",
            vec![env_dir.join("forge-pod-gc.yaml")],
        ),
        (
            "forge-host-firewall",
            "mission-control",
            "forge-host-firewall",
            vec![env_dir.join("forge-host-firewall.yaml")],
        ),
        (
            "postgres-manager",
            "database",
            "postgres-manager",
            vec![env_dir.join("postgres-manager.yaml")],
        ),
        (
            "forge-mcp-postgres",
            "database",
            "forge-mcp-postgres",
            vec![
                env_dir.join("mcp-postgres.yaml"),
                k8s_root.join("examples/mcp-postgres-values.example.yaml"),
            ],
        ),
    ] {
        let out = render
            .run(HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: chart.into(),
                values_files: files,
                set_values: BTreeMap::new(),
                set_string_values: BTreeMap::new(),
            })
            .unwrap_or_else(|e| panic!("failed to render {release}: {e}"));
        let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
            .unwrap()
            .into_iter()
            .map(|d| serde_json::to_value(d).unwrap())
            .collect();
        assert!(!docs.is_empty());
        check_rendered_images(&docs, release);

        if matches!(
            release,
            "forge-portal" | "forge-mcp" | "forge-source-agent" | "forge-pg-proxy"
        ) {
            let deploy = docs.iter().find(|d| d["kind"] == "Deployment").unwrap();
            let inits = deploy["spec"]["template"]["spec"]["initContainers"]
                .as_array()
                .unwrap();
            assert!(
                inits
                    .iter()
                    .all(|c| c["name"] != "verify-main-release"
                        && c["name"] != "verify-portal-assets"),
                "{release} should skip optional sha256sum initContainers when sha256 is omitted"
            );
        }
    }

    // Reject :latest on HAProxy bridgeImage, NATS, and MCP-Postgres gateway.
    assert!(render
        .run(HelmTemplateInput {
            release: "forge-portal".into(),
            namespace: "mission-control".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-portal.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: [(
                "portal.bridgeImage".into(),
                "docker.io/library/haproxy:latest".into(),
            )]
            .into(),
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            release: "forge-jetstream".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-jetstream".into(),
            values_files: vec![env_dir.join("forge-jetstream.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: [("image".into(), "docker.io/library/nats:latest".into())].into(),
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            release: "forge-mcp-postgres".into(),
            namespace: "database".into(),
            chart_dir: "forge-mcp-postgres".into(),
            values_files: vec![
                env_dir.join("mcp-postgres.yaml"),
                k8s_root.join("examples/mcp-postgres-values.example.yaml"),
            ],
            set_values: BTreeMap::new(),
            set_string_values: [(
                "gateway.image".into(),
                "ghcr.io/homelab-forge/forge-mcp-db:latest".into(),
            )]
            .into(),
        })
        .is_err());
}
