//! Static and Helm-rendered contract checks for interactive Codex and Muse K3s workbenches,
//! `ValidatingAdmissionPolicy` workbench admission gating, and `/distribution` -> `/run/forge-tools`
//! staging of `forge-proxy-bootstrap` and `forge-workspace-control`.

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
    path::{Path, PathBuf},
    sync::Arc,
};

const CANONICAL_BASE_TAG: &str = "localhost/forge-base:rust-1.97.1-bookworm-v2";

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read directory") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn workbenches_and_runtime_templates_eliminate_in_image_forge_binaries_and_enforce_scope() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut files = Vec::new();
    collect_files(&k8s_root, &mut files);
    assert!(!files.is_empty());

    for file in &files {
        assert_ne!(
            file.extension().and_then(|e| e.to_str()),
            Some("sh"),
            "shell script forbidden under k8s/: {}",
            file.display()
        );
        if let Ok(text) = fs::read_to_string(file) {
            assert!(
                !text.contains("/usr/lib/forge"),
                "stale in-image /usr/lib/forge reference in {}",
                file.display()
            );
        }
    }

    let runtime_values: serde_yaml_ng::Value = serde_yaml_ng::from_str(
        &fs::read_to_string(k8s_root.join("charts/forge-runtime/values.yaml")).unwrap(),
    )
    .unwrap();
    let infra = &runtime_values["proxyInfrastructure"];
    assert_eq!(infra["image"].as_str(), Some(CANONICAL_BASE_TAG));
    assert_eq!(
        infra["proxyBootstrapSubPath"].as_str(),
        Some("current/bin/forge-proxy-bootstrap")
    );
    assert_eq!(
        infra["workspaceControlSubPath"].as_str(),
        Some("current/bin/forge-workspace-control")
    );
    let interactive: Vec<_> = infra["interactiveAgents"]
        .as_sequence()
        .expect("interactiveAgents sequence")
        .iter()
        .map(|v| v.as_str().expect("string agent"))
        .collect();
    assert_eq!(interactive, vec!["codex", "muse"]);

    for agent in ["codex", "muse"] {
        let wb_path = k8s_root
            .join("environments/mission-control")
            .join(format!("forge-{agent}-workbench.yaml"));
        let doc: serde_yaml_ng::Value =
            serde_yaml_ng::from_str(&fs::read_to_string(&wb_path).unwrap()).unwrap();
        let expected_branch = format!("feature/{agent}");
        let expected_claim = format!("forge-{agent}-proxy-smoke-workspace");
        assert_eq!(doc["image"].as_str(), Some(CANONICAL_BASE_TAG));
        assert_eq!(doc["agent"].as_str(), Some(agent));
        assert_eq!(doc["branch"].as_str(), Some(expected_branch.as_str()));
        assert_eq!(
            doc["workspaceClaim"].as_str(),
            Some(expected_claim.as_str())
        );
        assert_eq!(
            doc["distributionClaim"].as_str(),
            Some("forge-main-binaries")
        );
        assert_eq!(doc["mountDistribution"].as_bool(), Some(true));
    }

    for headless_only in ["agy", "grok"] {
        let forbidden = k8s_root
            .join("environments/mission-control")
            .join(format!("forge-{headless_only}-workbench.yaml"));
        assert!(
            !forbidden.exists(),
            "headless-only agent {headless_only} must not declare an interactive workbench file"
        );
    }
}

fn render_docs(render: &HelmTemplateTask<CliHelmClient>, input: HelmTemplateInput) -> Vec<Value> {
    let out = render.run(input).expect("helm render must succeed");
    parse_rendered_documents(&out.manifest_yaml)
        .expect("parse rendered YAML")
        .into_iter()
        .map(|d| serde_json::to_value(d).expect("json value"))
        .collect()
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn helm_renders_workbenches_proxy_tool_staging_and_admission_policies() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let env_dir = k8s_root.join("environments/mission-control");

    for agent in ["codex", "muse"] {
        let release = format!("forge-{agent}-workbench");
        let docs = render_docs(
            &render,
            HelmTemplateInput {
                release: release.clone(),
                namespace: "cicd".into(),
                chart_dir: "forge-agent-workbench".into(),
                values_files: vec![env_dir.join(format!("{release}.yaml"))],
                set_values: BTreeMap::new(),
                set_string_values: BTreeMap::new(),
            },
        );
        assert_eq!(
            docs.len(),
            2,
            "workbench renders Deployment + NetworkPolicy only"
        );
        let deploy = docs.iter().find(|d| d["kind"] == "Deployment").unwrap();
        assert_eq!(deploy["metadata"]["name"], release);
        assert_eq!(deploy["spec"]["strategy"]["type"], "Recreate");
        let pod = &deploy["spec"]["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"], false);
        assert_eq!(pod["enableServiceLinks"], false);
        assert_eq!(
            pod["nodeSelector"]["kubernetes.io/hostname"],
            "mission-control"
        );
        assert!(pod.get("initContainers").is_none());

        let containers = pod["containers"].as_array().unwrap();
        assert_eq!(containers.len(), 1);
        let wb = &containers[0];
        assert_eq!(wb["name"], "workbench");
        assert_eq!(wb["image"], CANONICAL_BASE_TAG);
        assert_eq!(
            wb["command"],
            serde_json::json!(["/usr/bin/sleep", "infinity"])
        );
        let env = wb["env"].as_array().unwrap();
        let env_val = |k: &str| {
            env.iter()
                .find(|e| e["name"] == k)
                .and_then(|e| e["value"].as_str())
                .unwrap()
        };
        assert_eq!(env_val("FORGE_AGENT"), agent);
        assert_eq!(env_val("FORGE_AGENT_BRANCH"), format!("feature/{agent}"));
        assert_eq!(
            env_val("CARGO_TARGET_DIR"),
            "/workspace/homelab/src/rust/target"
        );

        if agent == "muse" {
            assert_eq!(pod["securityContext"]["runAsUser"], 0);
            assert_eq!(pod["securityContext"]["runAsNonRoot"], false);
            assert_eq!(wb["securityContext"]["privileged"], true);
            assert_eq!(wb["securityContext"]["readOnlyRootFilesystem"], true);
        } else {
            assert_eq!(pod["securityContext"]["runAsUser"], 1000);
            assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
            assert!(wb["securityContext"].get("privileged").is_none());
            assert_eq!(wb["securityContext"]["allowPrivilegeEscalation"], false);
            assert_eq!(wb["securityContext"]["readOnlyRootFilesystem"], true);
        }

        let mounts = wb["volumeMounts"].as_array().unwrap();
        for sub in ["homelab", "coverage", "home", "binaries"] {
            assert!(mounts.iter().any(|m| {
                m["name"] == "workspace"
                    && m["subPath"] == sub
                    && m["mountPath"] == format!("/workspace/{sub}")
            }));
        }
        assert!(mounts.iter().any(|m| {
            m["name"] == "distribution"
                && m["mountPath"] == "/distribution"
                && m["readOnly"] == true
        }));

        let netpol = docs.iter().find(|d| d["kind"] == "NetworkPolicy").unwrap();
        assert!(netpol["spec"]["ingress"].as_array().unwrap().is_empty());
        let egress = netpol["spec"]["egress"].as_array().unwrap();
        assert_eq!(egress.len(), 3);
        let blocked = egress[2]["to"][0]["ipBlock"]["except"].as_array().unwrap();
        assert!(blocked.iter().any(|c| c == "192.168.0.0/16"));
        assert!(blocked.iter().any(|c| c == "10.0.0.0/8"));
    }

    for rejected_agent in ["agy", "grok"] {
        let err = render
            .run(HelmTemplateInput {
                release: format!("forge-{rejected_agent}-workbench"),
                namespace: "cicd".into(),
                chart_dir: "forge-agent-workbench".into(),
                values_files: Vec::new(),
                set_values: BTreeMap::new(),
                set_string_values: [
                    ("agent".into(), rejected_agent.into()),
                    ("image".into(), CANONICAL_BASE_TAG.into()),
                ]
                .into(),
            })
            .unwrap_err();
        assert!(err
            .to_string()
            .contains("only supported for codex and muse"));
    }

    let base_codex_wb = HelmTemplateInput {
        release: "forge-codex-workbench".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-agent-workbench".into(),
        values_files: vec![env_dir.join("forge-codex-workbench.yaml")],
        set_values: BTreeMap::new(),
        set_string_values: BTreeMap::new(),
    };
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [("image".into(), "localhost/forge-base:latest".into())].into(),
            ..base_codex_wb.clone()
        })
        .is_ok());
    for (bad_input, needle) in [
        (
            HelmTemplateInput {
                namespace: "mission-control".into(),
                ..base_codex_wb.clone()
            },
            "belong in cicd",
        ),
        (
            HelmTemplateInput {
                release: "wrong-name".into(),
                ..base_codex_wb.clone()
            },
            "release name must match forge-codex-workbench",
        ),
        (
            HelmTemplateInput {
                set_string_values: [("image".into(), "docker.io/library/rust:latest".into())]
                    .into(),
                ..base_codex_wb.clone()
            },
            "without a digest",
        ),
        (
            HelmTemplateInput {
                set_string_values: [(
                    "image".into(),
                    format!("localhost/forge-base:latest@sha256:{}", "c".repeat(64)),
                )]
                .into(),
                ..base_codex_wb.clone()
            },
            "without a digest",
        ),
        (
            HelmTemplateInput {
                set_string_values: [(
                    "workspaceClaim".into(),
                    "forge-muse-proxy-smoke-workspace".into(),
                )]
                .into(),
                ..base_codex_wb.clone()
            },
            "own agent's persistent workspace PVC",
        ),
        (
            HelmTemplateInput {
                set_string_values: [(
                    "distributionClaim".into(),
                    "forge-codex-proxy-smoke-workspace".into(),
                )]
                .into(),
                ..base_codex_wb
            },
            "agent-owned claims cannot provide the shared binary distribution",
        ),
    ] {
        let err = render.run(bad_input).unwrap_err().to_string();
        assert!(err.contains(needle), "expected {needle:?} in {err:?}");
    }

    let sup_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: "forge-workspace-supervisor".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-workspace-supervisor.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );
    for (agent, expected_enabled) in [
        ("codex", true),
        ("muse", true),
        ("agy", false),
        ("grok", false),
    ] {
        let vap = sup_docs
            .iter()
            .find(|d| {
                d["kind"] == "ValidatingAdmissionPolicy"
                    && d["metadata"]["name"] == format!("forge-{agent}-workspace-pods")
            })
            .unwrap();
        let vars = vap["spec"]["variables"].as_array().unwrap();
        let wb_expr = vars
            .iter()
            .find(|v| v["name"] == "workbench")
            .and_then(|v| v["expression"].as_str())
            .unwrap();
        if expected_enabled {
            assert!(wb_expr.contains("forge.thedevex.com/workbench-agent"));
        } else {
            assert_eq!(wb_expr, "false");
        }
        let proxy_expr = vap["spec"]["validations"]
            .as_array()
            .unwrap()
            .last()
            .and_then(|v| v["expression"].as_str())
            .unwrap();
        assert!(proxy_expr.contains("variables.workbench"));
        assert!(proxy_expr.contains("/run/forge-tools/forge-proxy-bootstrap"));
    }

    for (key, bad_val, needle) in [
        (
            "proxyInfrastructure.proxyBootstrapSubPath",
            "../forge-proxy-bootstrap",
            "proxyBootstrapSubPath",
        ),
        (
            "proxyInfrastructure.workspaceControlSubPath",
            "/usr/lib/forge/forge-workspace-control",
            "workspaceControlSubPath",
        ),
    ] {
        let err = render
            .run(HelmTemplateInput {
                release: "forge-codex-proxy-smoke".into(),
                namespace: "cicd".into(),
                chart_dir: "forge-runtime".into(),
                values_files: vec![env_dir.join("forge-codex-proxy-smoke.yaml")],
                set_values: BTreeMap::new(),
                set_string_values: [(key.into(), bad_val.into())].into(),
            })
            .unwrap_err()
            .to_string();
        assert!(err.contains(needle), "expected {needle:?} in {err:?}");
    }
}
