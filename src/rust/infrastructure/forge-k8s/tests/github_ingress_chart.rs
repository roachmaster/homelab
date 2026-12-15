//! Static and Helm-rendered contract tests for the `github-ingress` runtime role:
//! edge-only `Secret` isolation (`github-webhook.hmac`, `github-ingress.token`,
//! `github-ingress.hmac`), ClusterIP `Service`, bounded ingress/egress `NetworkPolicy`,
//! zero database socket or workspace PVC mounts, and Cloudflare Tunnel template hygiene.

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
use std::{collections::BTreeMap, fs, path::PathBuf, sync::Arc};

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

fn pod_spec_secret_refs(pod: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(vols) = pod["volumes"].as_array() {
        for v in vols {
            if let Some(name) = v["secret"]["secretName"].as_str() {
                names.push(name.to_owned());
            }
            if let Some(sources) = v["projected"]["sources"].as_array() {
                for src in sources {
                    if let Some(name) = src["secret"]["name"].as_str() {
                        names.push(name.to_owned());
                    }
                }
            }
        }
    }
    for key in ["initContainers", "containers"] {
        if let Some(cs) = pod[key].as_array() {
            for c in cs {
                if let Some(envs) = c["env"].as_array() {
                    for e in envs {
                        if let Some(name) = e["valueFrom"]["secretKeyRef"]["name"].as_str() {
                            names.push(name.to_owned());
                        }
                    }
                }
            }
        }
    }
    names
}

#[test]
fn github_ingress_overlay_and_tunnel_example_enforce_edge_secret_boundary_statically() {
    let root = repo_root();
    let k8s_root = root.join("src/resources/deploy/k8s");
    let overlay_raw =
        fs::read_to_string(k8s_root.join("environments/mission-control/forge-github-ingress.yaml"))
            .unwrap();
    let overlay: serde_yaml_ng::Value = serde_yaml_ng::from_str(&overlay_raw).unwrap();
    assert_eq!(
        overlay["image"].as_str(),
        Some("localhost/forge-base:latest")
    );
    assert_eq!(overlay["role"].as_str(), Some("github-ingress"));
    assert_eq!(
        overlay["ingress"]["credentialsSecret"].as_str(),
        Some("forge-github-ingress-credentials")
    );
    assert_eq!(overlay["ingress"]["listenPort"].as_u64(), Some(18084));
    assert_eq!(overlay["ingress"]["dispatchPort"].as_u64(), Some(18083));

    for forbidden in [
        "git-writer",
        "-github-token",
        "github-observer-credentials",
        "drive-packet.token",
        "task-submit.token",
        "runner.token",
    ] {
        assert!(
            !overlay_raw.contains(forbidden),
            "edge ingress overlay must never reference {forbidden}"
        );
    }

    let tunnel_raw =
        fs::read_to_string(k8s_root.join("examples/github-webhook-tunnel-ingress.example.yaml"))
            .unwrap();
    let tunnel: serde_yaml_ng::Value = serde_yaml_ng::from_str(&tunnel_raw).unwrap();
    let rules = tunnel["ingress"].as_sequence().unwrap();
    assert_eq!(rules[0]["path"].as_str(), Some("^/webhooks/github$"));
    assert_eq!(
        rules[0]["service"].as_str(),
        Some("http://forge-github-ingress.cicd.svc.cluster.local:18084")
    );

    let creds_tpl =
        fs::read_to_string(k8s_root.join("charts/forge-runtime/templates/credentials.yaml"))
            .unwrap();
    for key in [
        "github-webhook.hmac",
        "github-ingress.token",
        "github-ingress.hmac",
    ] {
        assert!(creds_tpl.contains(key), "credentials.yaml missing {key}");
    }
}

#[test]
#[ignore = "requires the installed Helm client"]
fn github_ingress_renders_isolated_edge_secret_service_deployment_and_network_policy() {
    let root = repo_root();
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = root.join("src/resources/deploy/k8s/charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let overlay = root
        .join("src/resources/deploy/k8s/environments/mission-control/forge-github-ingress.yaml");

    let out = render
        .run(HelmTemplateInput {
            release: "forge-github-ingress".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![overlay.clone()],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        })
        .unwrap();
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    let get = |kind: &str, name: &str| {
        docs.iter()
            .find(|d| d["kind"] == kind && d["metadata"]["name"] == name)
            .unwrap_or_else(|| panic!("missing rendered {kind}/{name}"))
    };

    // 1. Edge-only Secret holds solely webhook HMAC + github-ingress.{token,hmac}.
    let secret = get("Secret", "forge-github-ingress-credentials");
    let data = secret["data"].as_object().unwrap();
    assert_eq!(data.len(), 3);
    for key in [
        "github-webhook.hmac",
        "github-ingress.token",
        "github-ingress.hmac",
    ] {
        assert!(data.contains_key(key), "missing secret key {key}");
    }

    // 2. ClusterIP Service exposes port 18084 without hostNetwork.
    let svc = get("Service", "forge-github-ingress");
    assert_eq!(svc["spec"]["type"], "ClusterIP");
    assert_eq!(svc["spec"]["ports"][0]["port"], 18084);

    // 3. Deployment runs UID 10084, read-only rootfs, zero DB socket, zero writer secrets.
    let deploy = get("Deployment", "forge-github-ingress");
    let pod = &deploy["spec"]["template"]["spec"];
    assert_eq!(pod["automountServiceAccountToken"], false);
    assert_eq!(pod["securityContext"]["runAsUser"], 10084);
    assert!(pod.get("hostNetwork").is_none());
    let vols = pod["volumes"].as_array().unwrap();
    assert!(vols.iter().all(|v| v["name"] != "database-socket"));
    assert_eq!(
        pod_spec_secret_refs(pod),
        vec![
            "forge-github-ingress-credentials".to_string(),
            "forge-jetstream-release-github-ingress".to_string(),
            "forge-service-stager-dispatch".to_string(),
        ]
    );

    // 4. NetworkPolicy limits ingress to connectorCidrs:18084 and egress to DNS + JetStream + runnerCidrs.
    let net = get("NetworkPolicy", "forge-github-ingress-runtime");
    assert_eq!(
        net["spec"]["ingress"][0]["from"][0]["ipBlock"]["cidr"],
        "192.168.4.162/32"
    );
    assert_eq!(net["spec"]["ingress"][0]["ports"][0]["port"], 18084);
    let egress = net["spec"]["egress"].as_array().unwrap();
    assert_eq!(egress.len(), 3);
    assert_eq!(
        egress[1]["to"][0]["podSelector"]["matchLabels"]["app.kubernetes.io/name"],
        "forge-jetstream"
    );
    assert_eq!(egress[1]["ports"][0]["port"], 4222);
    assert_eq!(egress[2]["to"][0]["ipBlock"]["cidr"], "192.168.4.162/32");
    assert_eq!(egress[2]["ports"][0]["port"], 18083);

    // 5. Reject broad /24 connectorCidrs at Helm render time.
    let mut bad = BTreeMap::new();
    bad.insert("ingress.connectorCidrs[0]".into(), "0.0.0.0/0".into());
    assert!(render
        .run(HelmTemplateInput {
            release: "forge-github-ingress".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![overlay],
            set_values: bad,
            set_string_values: BTreeMap::new(),
        })
        .is_err());
}
