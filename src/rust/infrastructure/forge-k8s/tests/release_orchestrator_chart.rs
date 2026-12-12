//! Static and Helm-rendered contracts for the sole Deployment restart Role,
//! the owned-PVC boot path, the `forge-release-orchestrator` and
//! `forge-event-relay` overlays, and the JetStream `orchestrator` identity.

use forge_clients::process::{boot::Config as ProcessConfig, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    port::CliHelmClient,
    runtime_release::orchestrator::ORCHESTRATOR_CONSUMER,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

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

fn helm_task() -> HelmTemplateTask<CliHelmClient> {
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = repo_root().join("src/resources/deploy/k8s/charts");
    helm.kubeconfig_path = None;
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process))
}

fn render_docs(task: &HelmTemplateTask<CliHelmClient>, input: HelmTemplateInput) -> Vec<Value> {
    let rendered = task
        .run(input)
        .expect("helm template render must succeed");
    parse_rendered_documents(&rendered.manifest_yaml)
        .expect("parse rendered YAML")
        .into_iter()
        .map(|doc| serde_json::to_value(doc).expect("serialize rendered doc"))
        .collect()
}

fn render_jetstream_docs(task: &HelmTemplateTask<CliHelmClient>) -> Vec<Value> {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    render_docs(
        task,
        HelmTemplateInput {
            release: "forge-jetstream".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-jetstream".into(),
            values_files: vec![env_dir.join("forge-jetstream.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    )
}

#[test]
fn orchestrator_overlay_renders_latest_binary_subpath_jetstream_label_and_resolvable_nats_secret() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let overlay_path = env_dir.join("forge-release-orchestrator.yaml");
    let raw_overlay = fs::read_to_string(&overlay_path).expect("read orchestrator overlay");
    let parsed_overlay: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&raw_overlay).expect("parse orchestrator overlay");
    assert_eq!(
        parsed_overlay["image"].as_str(),
        Some("localhost/forge-base:latest")
    );
    assert_eq!(
        parsed_overlay["orchestrator"]["binarySubPath"].as_str(),
        Some("latest/bin/forge-release-orchestrator"),
        "orchestrator overlay must use publisher's latest/bin/ layout, not stale current/bin/"
    );
    assert_eq!(
        parsed_overlay["orchestrator"]["distributionClaim"].as_str(),
        Some("forge-release-binaries")
    );
    assert_eq!(
        parsed_overlay["orchestrator"]["ownedHostRoot"].as_str(),
        Some("/var/lib/forge-release/owned")
    );
    assert!(
        !raw_overlay.contains("runner.mission-control.internal"),
        "orchestrator overlay must not reference phantom runner hostname"
    );

    let task = helm_task();
    let docs = render_docs(
        &task,
        HelmTemplateInput {
            release: "forge-release-orchestrator".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![overlay_path.clone()],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );

    let deploy = docs
        .iter()
        .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == "forge-release-orchestrator")
        .expect("missing forge-release-orchestrator Deployment");
    let pod_meta = &deploy["spec"]["template"]["metadata"];
    assert_eq!(
        pod_meta["labels"]["forge.thedevex.com/jetstream-client"].as_str(),
        Some("true"),
        "orchestrator pod must carry forge.thedevex.com/jetstream-client=true so forge-jetstream-isolation permits TCP:4222"
    );

    let pod_spec = &deploy["spec"]["template"]["spec"];
    assert_eq!(pod_spec["serviceAccountName"], "forge-release-orchestrator");
    assert_eq!(pod_spec["automountServiceAccountToken"], true);

    let stage_init = pod_spec["initContainers"]
        .as_array()
        .expect("initContainers")
        .iter()
        .find(|c| c["name"] == "stage-orchestrator")
        .expect("missing stage-orchestrator initContainer");
    assert_eq!(
        stage_init["command"],
        serde_json::json!([
            "/usr/bin/install",
            "-m",
            "0555",
            "/global-release/latest/bin/forge-release-orchestrator",
            "/run/forge-orchestrator/forge-release-orchestrator"
        ])
    );

    let nats_vol = pod_spec["volumes"]
        .as_array()
        .expect("volumes")
        .iter()
        .find(|v| v["name"] == "orchestrator-nats")
        .expect("missing orchestrator-nats volume");
    let nats_secret_name = nats_vol["secret"]["secretName"]
        .as_str()
        .expect("orchestrator-nats secretName");
    assert_eq!(nats_secret_name, "forge-jetstream-orchestrator");

    // Verify the referenced natsSecret is declaratively provisioned by forge-jetstream in cicd.
    let js_docs = render_jetstream_docs(&task);
    assert!(
        js_docs.iter().any(|d| d["kind"] == "Secret"
            && d["metadata"]["name"] == nats_secret_name
            && d["metadata"]["namespace"] == "cicd"),
        "orchestrator natsSecret `{nats_secret_name}` must be resolvable in rendered forge-jetstream Secrets"
    );

    // Reject stale current/bin/forge-release-orchestrator at template time.
    let stale_render = task.run(HelmTemplateInput {
        release: "forge-release-orchestrator".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-runtime".into(),
        values_files: vec![overlay_path],
        set_values: BTreeMap::new(),
        set_string_values: [(
            "orchestrator.binarySubPath".into(),
            "current/bin/forge-release-orchestrator".into(),
        )]
        .into(),
    });
    assert!(
        stale_render.is_err(),
        "forge-runtime must reject stale current/bin/forge-release-orchestrator binarySubPath"
    );
}

#[test]
fn jetstream_chart_renders_orchestrator_user_secret_and_minimal_grants() {
    let task = helm_task();
    let docs = render_jetstream_docs(&task);

    let config_map = docs
        .iter()
        .find(|d| d["kind"] == "ConfigMap" && d["metadata"]["name"] == "forge-jetstream")
        .expect("missing forge-jetstream ConfigMap");
    let nats_conf = config_map["data"]["nats-server.conf"]
        .as_str()
        .expect("missing rendered nats-server.conf");

    let (_, after_user) = nats_conf
        .split_once("user: \"orchestrator\"")
        .expect("rendered nats-server.conf missing user \"orchestrator\"");
    let (user_block, _) = after_user
        .split_once("\n    }")
        .expect("unclosed orchestrator user block");
    assert!(
        user_block.contains("password: $FORGE_JS_ORCHESTRATOR_PASSWORD"),
        "orchestrator user must read password from $FORGE_JS_ORCHESTRATOR_PASSWORD"
    );
    for grant in [
        "\"$JS.API.STREAM.INFO.FORGE_ORCHESTRATOR\"",
        &format!("\"$JS.API.CONSUMER.INFO.FORGE_ORCHESTRATOR.{ORCHESTRATOR_CONSUMER}\""),
        &format!("\"$JS.API.CONSUMER.MSG.NEXT.FORGE_ORCHESTRATOR.{ORCHESTRATOR_CONSUMER}\""),
        &format!("\"$JS.ACK.FORGE_ORCHESTRATOR.{ORCHESTRATOR_CONSUMER}.>\""),
        "\"forge.defects.release.*\"",
        "\"_INBOX.orchestrator.>\"",
    ] {
        assert!(
            user_block.contains(grant),
            "orchestrator user block missing required grant {grant}:\n{user_block}"
        );
    }
    for forbidden in [
        "FORGE_ORCHESTRATOR.>",
        "FORGE_TASKS",
        "FORGE_RELEASES",
        "FORGE_WORKSPACES",
        "FORGE_GUARDIANS",
    ] {
        assert!(
            !user_block.contains(forbidden),
            "orchestrator user must stay minimal and must not grant {forbidden}"
        );
    }

    let secret = docs
        .iter()
        .find(|d| {
            d["kind"] == "Secret"
                && d["metadata"]["name"] == "forge-jetstream-orchestrator"
                && d["metadata"]["namespace"] == "cicd"
        })
        .expect("missing forge-jetstream-orchestrator Secret in cicd");
    assert_eq!(
        secret["metadata"]["annotations"]["helm.sh/resource-policy"],
        "keep"
    );
    assert_eq!(
        secret["data"]["username"].as_str(),
        Some("b3JjaGVzdHJhdG9y"),
        "forge-jetstream-orchestrator username must base64-encode `orchestrator`"
    );
    assert!(
        secret["data"]["password"]
            .as_str()
            .is_some_and(|pw| !pw.is_empty()),
        "forge-jetstream-orchestrator password must be non-empty"
    );

    let sts = docs
        .iter()
        .find(|d| d["kind"] == "StatefulSet" && d["metadata"]["name"] == "forge-jetstream")
        .expect("missing forge-jetstream StatefulSet");
    let env = sts["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .expect("nats env");
    assert!(
        env.contains(&serde_json::json!({
            "name": "FORGE_JS_ORCHESTRATOR_PASSWORD",
            "valueFrom": {
                "secretKeyRef": {
                    "name": "forge-jetstream-orchestrator",
                    "key": "password"
                }
            }
        })),
        "forge-jetstream StatefulSet must wire FORGE_JS_ORCHESTRATOR_PASSWORD from forge-jetstream-orchestrator Secret"
    );
}

#[test]
fn event_relay_overlay_renders_with_http_dispatch_origin_and_stager_wiring() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let overlay_path = env_dir.join("forge-event-relay.yaml");
    let raw_overlay = fs::read_to_string(&overlay_path)
        .expect("forge-event-relay.yaml overlay must be codified in environments/mission-control");
    assert!(
        !raw_overlay.contains("runner.mission-control.internal"),
        "forge-event-relay.yaml must not reference phantom runner hostname"
    );

    let task = helm_task();
    let rendered = task
        .run(HelmTemplateInput {
            release: "forge-event-relay".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![overlay_path],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        })
        .expect("helm template render for forge-event-relay.yaml must succeed");
    assert!(
        !rendered.manifest_yaml.contains("runner.mission-control.internal"),
        "rendered forge-event-relay manifest must not reference phantom runner hostname"
    );
    let docs: Vec<Value> = parse_rendered_documents(&rendered.manifest_yaml)
        .expect("parse rendered relay YAML")
        .into_iter()
        .map(|doc| serde_json::to_value(doc).expect("serialize rendered doc"))
        .collect();

    let deploy = docs
        .iter()
        .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == "forge-event-relay")
        .expect("missing forge-event-relay Deployment");
    let pod = &deploy["spec"]["template"]["spec"];

    let stager = pod["containers"]
        .as_array()
        .expect("containers")
        .iter()
        .find(|c| c["name"] == "release-stager")
        .expect("missing release-stager sidecar in forge-event-relay");
    let stager_env = stager["env"].as_array().expect("stager env");
    assert!(
        stager_env.contains(&serde_json::json!({
            "name": "FORGE_STAGER_DISPATCH_ORIGIN",
            "value": "http://192.168.4.162:18083"
        })),
        "forge-event-relay stager must use HTTP LAN dispatch origin http://192.168.4.162:18083"
    );
    assert!(
        stager_env.contains(&serde_json::json!({
            "name": "FORGE_STAGER_DISPATCH_TOKEN",
            "valueFrom": {
                "secretKeyRef": {
                    "name": "forge-service-stager-dispatch",
                    "key": "token"
                }
            }
        })),
        "forge-event-relay stager must wire FORGE_STAGER_DISPATCH_TOKEN from forge-service-stager-dispatch"
    );

    let stage_init = pod["initContainers"]
        .as_array()
        .expect("initContainers")
        .iter()
        .find(|c| c["name"] == "stage-service-stager")
        .expect("missing stage-service-stager initContainer");
    assert!(stage_init["env"]
        .as_array()
        .expect("init env")
        .contains(&serde_json::json!({
            "name": "FORGE_STAGER_SOURCE_PATH",
            "value": "/distribution/latest/bin/forge-service-stager"
        })));

    let relay_container = pod["containers"]
        .as_array()
        .expect("containers")
        .iter()
        .find(|c| c["name"] == "forge")
        .expect("missing forge container");
    let relay_env = relay_container["env"].as_array().expect("relay env");
    assert!(relay_env.contains(&serde_json::json!({
        "name": "FORGE_ROLE",
        "value": "event-relay"
    })));
    assert!(relay_env.contains(&serde_json::json!({
        "name": "FORGE_RELAY_OWNER",
        "value": "mission-control"
    })));

    let stager_nats_vol = pod["volumes"]
        .as_array()
        .expect("volumes")
        .iter()
        .find(|v| v["name"] == "stager-nats")
        .expect("missing stager-nats volume");
    assert_eq!(
        stager_nats_vol["secret"]["secretName"],
        "forge-jetstream-release-event-relay"
    );

    let js_docs = render_jetstream_docs(&task);
    assert!(
        js_docs.iter().any(|d| d["kind"] == "Secret"
            && d["metadata"]["name"] == "forge-jetstream-release-event-relay"
            && d["metadata"]["namespace"] == "cicd"),
        "forge-jetstream-release-event-relay Secret must be resolvable in rendered forge-jetstream Secrets"
    );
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
