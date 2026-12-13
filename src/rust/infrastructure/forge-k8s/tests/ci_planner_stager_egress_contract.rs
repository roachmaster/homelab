//! Helm-rendered contract checks pinning `forge-ci-planner`'s `release-stager`
//! JetStream egress (`TCP 4222` to `forge-jetstream` + `UDP/TCP 53` to `kube-dns`),
//! pod `jetstream-client` label, `forge-jetstream-release-ci` credential wiring,
//! and preserved planning-mode loopback bind (`127.0.0.1:8792`).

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
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs, path::PathBuf, sync::Arc};

const CI_RELEASE: &str = "forge-ci-planner";
const CI_NAMESPACE: &str = "cicd";
const CI_NETPOL_NAME: &str = "forge-ci-planner-runtime";
const JETSTREAM_RELEASE: &str = "forge-jetstream";
const EXPECTED_STAGER_NATS_URL: &str = "nats://forge-jetstream.cicd.svc.cluster.local:4222";
const EXPECTED_STAGER_NATS_SECRET: &str = "forge-jetstream-release-ci";
const EXPECTED_STAGER_NATS_CREDS_DIR: &str = "/run/forge-stager-nats";
const EXPECTED_RELEASE_CI_USER_B64: &str = "cmVsZWFzZS1jaQ=="; // base64("release-ci")

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

fn helm_render_task() -> HelmTemplateTask<CliHelmClient> {
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = repo_root().join("src/resources/deploy/k8s/charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process))
}

fn render_docs(task: &HelmTemplateTask<CliHelmClient>, input: HelmTemplateInput) -> Vec<Value> {
    let out = task.run(input).expect("Helm template render must succeed");
    parse_rendered_documents(&out.manifest_yaml)
        .expect("rendered YAML documents must parse")
        .into_iter()
        .map(|doc| serde_json::to_value(doc).expect("convert rendered YAML doc to JSON"))
        .collect()
}

fn assert_ci_planner_jetstream_egress(ci_docs: &[Value]) -> Result<(), String> {
    let deploy = ci_docs
        .iter()
        .find(|doc| doc["kind"] == "Deployment" && doc["metadata"]["name"] == CI_RELEASE)
        .ok_or_else(|| format!("missing Deployment/{CI_RELEASE}"))?;
    let pod_labels = &deploy["spec"]["template"]["metadata"]["labels"];
    if pod_labels["app.kubernetes.io/name"].as_str() != Some(CI_RELEASE) {
        return Err(format!(
            "Deployment/{CI_RELEASE} pod missing app.kubernetes.io/name={CI_RELEASE}"
        ));
    }
    if pod_labels["forge.thedevex.com/role"].as_str() != Some("ci") {
        return Err(format!(
            "Deployment/{CI_RELEASE} pod missing forge.thedevex.com/role=ci"
        ));
    }
    if pod_labels["forge.thedevex.com/jetstream-client"].as_str() != Some("true") {
        return Err(format!(
            "Deployment/{CI_RELEASE} pod missing forge.thedevex.com/jetstream-client=\"true\""
        ));
    }

    let policy = ci_docs
        .iter()
        .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == CI_NETPOL_NAME)
        .ok_or_else(|| format!("missing NetworkPolicy/{CI_NETPOL_NAME}"))?;
    let spec = &policy["spec"];
    let match_labels = &spec["podSelector"]["matchLabels"];
    if match_labels["app.kubernetes.io/name"].as_str() != Some(CI_RELEASE)
        || match_labels["forge.thedevex.com/role"].as_str() != Some("ci")
    {
        return Err(format!(
            "NetworkPolicy/{CI_NETPOL_NAME} podSelector drifted: {match_labels}"
        ));
    }

    let policy_types = spec["policyTypes"]
        .as_array()
        .ok_or_else(|| format!("NetworkPolicy/{CI_NETPOL_NAME} missing policyTypes"))?;
    if !policy_types.contains(&json!("Egress")) || !policy_types.contains(&json!("Ingress")) {
        return Err(format!(
            "NetworkPolicy/{CI_NETPOL_NAME} must declare policyTypes [Ingress, Egress], got {policy_types:?}"
        ));
    }

    let egress = spec["egress"]
        .as_array()
        .ok_or_else(|| format!("NetworkPolicy/{CI_NETPOL_NAME} missing egress list"))?;

    let expected_jetstream_peer = json!({
        "podSelector": {
            "matchLabels": {
                "app.kubernetes.io/name": "forge-jetstream"
            }
        }
    });
    let has_jetstream_4222 = egress.iter().any(|rule| {
        rule["to"]
            .as_array()
            .is_some_and(|peers| peers.contains(&expected_jetstream_peer))
            && rule["ports"].as_array().is_some_and(|ports| {
                ports
                    .iter()
                    .any(|p| p["protocol"] == "TCP" && p["port"] == 4222)
            })
    });
    if !has_jetstream_4222 {
        return Err(format!(
            "NetworkPolicy/{CI_NETPOL_NAME} lacks TCP 4222 egress rule to podSelector app.kubernetes.io/name=forge-jetstream (egress={egress:?})"
        ));
    }

    let expected_dns_peer = json!({
        "namespaceSelector": {
            "matchLabels": {
                "kubernetes.io/metadata.name": "kube-system"
            }
        },
        "podSelector": {
            "matchLabels": {
                "k8s-app": "kube-dns"
            }
        }
    });
    let has_kube_dns_53 = egress.iter().any(|rule| {
        let matches_peer = rule["to"]
            .as_array()
            .is_some_and(|peers| peers.contains(&expected_dns_peer));
        let matches_ports = rule["ports"].as_array().is_some_and(|ports| {
            ports
                .iter()
                .any(|p| p["protocol"] == "UDP" && p["port"] == 53)
                && ports
                    .iter()
                    .any(|p| p["protocol"] == "TCP" && p["port"] == 53)
        });
        matches_peer && matches_ports
    });
    if !has_kube_dns_53 {
        return Err(format!(
            "NetworkPolicy/{CI_NETPOL_NAME} lacks UDP/TCP 53 egress rule to kube-system/kube-dns (egress={egress:?})"
        ));
    }

    Ok(())
}

#[test]
fn ci_planner_overlay_permits_stager_jetstream_egress_and_preserves_planning_bind() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let render = helm_render_task();

    let ci_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: CI_RELEASE.into(),
            namespace: CI_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-ci.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );

    assert_ci_planner_jetstream_egress(&ci_docs)
        .unwrap_or_else(|err| panic!("CI planner JetStream egress contract failed: {err}"));

    // Preserve planning-mode loopback bind (127.0.0.1:8792).
    let planner_cm = ci_docs
        .iter()
        .find(|doc| doc["kind"] == "ConfigMap" && doc["metadata"]["name"] == CI_RELEASE)
        .expect("missing ConfigMap/forge-ci-planner");
    let planner_cfg: Value =
        serde_json::from_str(planner_cm["data"]["config.json"].as_str().unwrap())
            .expect("parse planner config.json");
    assert_eq!(planner_cfg["mode"], "planning");
    assert_eq!(planner_cfg["bind_addr"], "127.0.0.1:8792");
    assert_eq!(
        planner_cfg["token_file"],
        "/opt/forge/private/operator.token"
    );
    assert!(planner_cfg["order2_command"].is_null());

    // Preserve Order-2 ingress rule (branch-guardian -> TCP 18092).
    let ci_netpol = ci_docs
        .iter()
        .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == CI_NETPOL_NAME)
        .expect("missing NetworkPolicy/forge-ci-planner-runtime");
    assert_eq!(
        ci_netpol["spec"]["ingress"],
        json!([{
            "from": [{
                "podSelector": {
                    "matchLabels": {
                        "forge.thedevex.com/role": "branch-guardian"
                    }
                }
            }],
            "ports": [{"protocol": "TCP", "port": 18092}]
        }])
    );

    // Verify CI release-stager JetStream credentials and Secret wiring match working roles.
    let deploy = ci_docs
        .iter()
        .find(|doc| doc["kind"] == "Deployment" && doc["metadata"]["name"] == CI_RELEASE)
        .expect("missing Deployment/forge-ci-planner");
    let pod_spec = &deploy["spec"]["template"]["spec"];
    let stager = pod_spec["containers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "release-stager")
        .expect("missing release-stager sidecar in forge-ci-planner");
    let stager_env = stager["env"].as_array().unwrap();
    for (name, expected) in [
        ("FORGE_ROLE", "ci"),
        ("FORGE_STAGER_NATS_URL", EXPECTED_STAGER_NATS_URL),
        (
            "FORGE_STAGER_NATS_CREDS_DIR",
            EXPECTED_STAGER_NATS_CREDS_DIR,
        ),
    ] {
        assert!(
            stager_env.contains(&json!({"name": name, "value": expected})),
            "release-stager missing env {name}={expected}"
        );
    }
    let stager_nats_mount = stager["volumeMounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "stager-nats")
        .expect("release-stager missing stager-nats volumeMount");
    assert_eq!(
        stager_nats_mount["mountPath"],
        EXPECTED_STAGER_NATS_CREDS_DIR
    );
    assert_eq!(stager_nats_mount["readOnly"], true);

    let stager_nats_vol = pod_spec["volumes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "stager-nats")
        .expect("forge-ci-planner missing stager-nats volume");
    assert_eq!(
        stager_nats_vol["secret"]["secretName"],
        EXPECTED_STAGER_NATS_SECRET
    );
    let default_mode = &stager_nats_vol["secret"]["defaultMode"];
    assert!(
        default_mode.as_str() == Some("0440") || default_mode.as_u64() == Some(0o440),
        "stager-nats Secret volume must use defaultMode 0440, got {default_mode}"
    );
    assert_eq!(
        stager_nats_vol["secret"]["items"],
        json!([
            {"key": "username", "path": "username"},
            {"key": "password", "path": "password"}
        ])
    );

    // Cross-check against forge-jetstream chart: ingress label, release-ci Secret, and broker ACL.
    let js_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: JETSTREAM_RELEASE.into(),
            namespace: CI_NAMESPACE.into(),
            chart_dir: "forge-jetstream".into(),
            values_files: vec![env_dir.join("forge-jetstream.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );
    let js_netpol = js_docs
        .iter()
        .find(|doc| {
            doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == "forge-jetstream-isolation"
        })
        .expect("missing NetworkPolicy/forge-jetstream-isolation");
    assert!(
        js_netpol["spec"]["ingress"][0]["from"]
            .as_array()
            .unwrap()
            .contains(&json!({
                "podSelector": {
                    "matchLabels": {
                        "forge.thedevex.com/jetstream-client": "true"
                    }
                }
            })),
        "forge-jetstream-isolation must accept TCP 4222 from jetstream-client=true pods in cicd"
    );

    let release_ci_secret = js_docs
        .iter()
        .find(|doc| {
            doc["kind"] == "Secret"
                && doc["metadata"]["name"] == EXPECTED_STAGER_NATS_SECRET
                && doc["metadata"]["namespace"] == CI_NAMESPACE
        })
        .expect("missing Secret/forge-jetstream-release-ci in cicd");
    assert_eq!(
        release_ci_secret["data"]["username"],
        EXPECTED_RELEASE_CI_USER_B64
    );
    assert!(
        !release_ci_secret["data"]["password"]
            .as_str()
            .unwrap_or("")
            .is_empty(),
        "forge-jetstream-release-ci password must be non-empty"
    );

    let js_cm = js_docs
        .iter()
        .find(|doc| doc["kind"] == "ConfigMap" && doc["metadata"]["name"] == JETSTREAM_RELEASE)
        .expect("missing ConfigMap/forge-jetstream");
    let nats_conf = js_cm["data"]["nats-server.conf"].as_str().unwrap();
    assert!(nats_conf.contains("user: \"release-ci\""));
    assert!(nats_conf.contains("password: $FORGE_JS_RELEASE_CI_PASSWORD"));
    assert!(nats_conf.contains("_INBOX.stager.ci.>"));
}

#[test]
fn ci_planner_stager_egress_is_gated_on_stager_enabled_and_rejects_missing_rules() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let render = helm_render_task();

    // Disabling the stager keeps role=ci deny-all egress and trips the stager egress check.
    let disabled_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: CI_RELEASE.into(),
            namespace: CI_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-ci.yaml")],
            set_values: BTreeMap::from([("ownedRelease.stager.enabled".into(), "false".into())]),
            set_string_values: BTreeMap::new(),
        },
    );
    let disabled_netpol = disabled_docs
        .iter()
        .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == CI_NETPOL_NAME)
        .expect("missing NetworkPolicy/forge-ci-planner-runtime");
    assert_eq!(
        disabled_netpol["spec"]["egress"],
        json!([]),
        "non-stager role=ci must preserve deny-all egress"
    );
    let disabled_err = assert_ci_planner_jetstream_egress(&disabled_docs).expect_err(
        "contract must fail when stager is disabled and JetStream client/egress disappear",
    );
    assert!(
        disabled_err.contains("jetstream-client"),
        "expected jetstream-client failure, got: {disabled_err}"
    );

    // Removing the 4222 egress rule while keeping pod labels must fail the contract explicitly.
    let mut ci_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: CI_RELEASE.into(),
            namespace: CI_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![env_dir.join("forge-ci.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );
    let mut missing_4222 = ci_docs.clone();
    let netpol_4222 = missing_4222
        .iter_mut()
        .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == CI_NETPOL_NAME)
        .unwrap();
    netpol_4222["spec"]["egress"] = json!([{
        "to": [{
            "namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "kube-system"}},
            "podSelector": {"matchLabels": {"k8s-app": "kube-dns"}}
        }],
        "ports": [{"protocol": "UDP", "port": 53}, {"protocol": "TCP", "port": 53}]
    }]);
    let err_4222 = assert_ci_planner_jetstream_egress(&missing_4222)
        .expect_err("contract must fail when TCP 4222 egress disappears");
    assert!(
        err_4222.contains("TCP 4222"),
        "expected TCP 4222 error, got: {err_4222}"
    );

    // Removing kube-dns 53 egress while keeping 4222 must also fail the contract explicitly.
    let netpol_dns = ci_docs
        .iter_mut()
        .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == CI_NETPOL_NAME)
        .unwrap();
    netpol_dns["spec"]["egress"] = json!([{
        "to": [{
            "podSelector": {"matchLabels": {"app.kubernetes.io/name": "forge-jetstream"}}
        }],
        "ports": [{"protocol": "TCP", "port": 4222}]
    }]);
    let err_dns = assert_ci_planner_jetstream_egress(&ci_docs)
        .expect_err("contract must fail when kube-dns UDP/TCP 53 egress disappears");
    assert!(
        err_dns.contains("kube-dns"),
        "expected kube-dns error, got: {err_dns}"
    );
}

#[test]
fn mission_control_stagers_can_reach_jetstream_and_runner_dispatch() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let render = helm_render_task();
    let mut missing = Vec::new();

    for (role, release, namespace, enable_stager) in [
        ("event-relay", "forge-event-relay", "cicd", false),
        ("ci", CI_RELEASE, CI_NAMESPACE, false),
        ("branch-guardian", "forge-branch-guardian", "cicd", false),
        ("github-observer", "forge-github-observer", "cicd", false),
        ("portal", "forge-portal", "mission-control", true),
        ("mcp", "forge-mcp", "mission-control", true),
        (
            "source-agent",
            "forge-source-agent",
            "mission-control",
            true,
        ),
        ("pg-proxy", "forge-pg-proxy", "database", true),
    ] {
        let mut set_values = BTreeMap::new();
        let mut set_string_values = BTreeMap::new();
        let (cidr, port) = if enable_stager {
            // These overlays leave the stager disabled. Exercise opt-in with a
            // different runner endpoint to verify that the rule is values-driven.
            set_values.insert("ownedRelease.stager.enabled".into(), "true".into());
            set_string_values.extend([
                (
                    "ownedRelease.stager.dispatchOrigin".into(),
                    "http://192.0.2.10:19083".into(),
                ),
                (
                    "ownedRelease.stager.dispatchSecret".into(),
                    "test-stager-dispatch".into(),
                ),
                (
                    "ownedRelease.stager.natsSecret".into(),
                    "test-stager-nats".into(),
                ),
            ]);
            ("192.0.2.10/32", 19083)
        } else {
            ("192.168.4.162/32", 18083)
        };

        let overlay = format!("forge-{role}.yaml");
        let docs = render_docs(
            &render,
            HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: "forge-runtime".into(),
                values_files: vec![env_dir.join(&overlay)],
                set_values,
                set_string_values,
            },
        );
        assert!(
            docs.iter().any(|doc| {
                doc["kind"] == "Deployment"
                    && doc["metadata"]["name"] == release
                    && doc["spec"]["template"]["spec"]["containers"]
                        .as_array()
                        .is_some_and(|containers| {
                            containers.iter().any(|c| c["name"] == "release-stager")
                        })
            }),
            "{overlay} must render a release-stager"
        );
        let policy_name = format!("{release}-runtime");
        let policy = docs
            .iter()
            .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == policy_name);
        let egress = policy
            .and_then(|doc| doc["spec"]["egress"].as_array())
            .map_or(&[][..], Vec::as_slice);
        let permits = |peer: Value, port: u16| {
            egress.iter().any(|rule| {
                rule["to"]
                    .as_array()
                    .is_some_and(|peers| peers.contains(&peer))
                    && rule["ports"].as_array().is_some_and(|ports| {
                        ports.contains(&json!({"protocol": "TCP", "port": port}))
                    })
            })
        };
        let mut jetstream = json!({
            "podSelector": {"matchLabels": {"app.kubernetes.io/name": JETSTREAM_RELEASE}}
        });
        if namespace != CI_NAMESPACE {
            jetstream["namespaceSelector"] = json!({
                "matchLabels": {"kubernetes.io/metadata.name": CI_NAMESPACE}
            });
        }
        if !permits(jetstream, 4222) {
            missing.push(format!(
                "{overlay} ({policy_name}): missing JetStream egress rule (TCP 4222)"
            ));
        }
        if !permits(json!({"ipBlock": {"cidr": cidr}}), port) {
            missing.push(format!(
                "{overlay} ({policy_name}): missing runner-dispatch egress rule ({cidr} TCP {port})"
            ));
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn cross_namespace_stagers_match_both_runtime_egress_and_broker_ingress() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let render = helm_render_task();

    let js_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: JETSTREAM_RELEASE.into(),
            namespace: CI_NAMESPACE.into(),
            chart_dir: "forge-jetstream".into(),
            values_files: vec![env_dir.join("forge-jetstream.yaml")],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );
    let broker_policy = js_docs
        .iter()
        .find(|doc| {
            doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == "forge-jetstream-isolation"
        })
        .expect("missing forge-jetstream-isolation NetworkPolicy");
    let broker_from = broker_policy["spec"]["ingress"][0]["from"]
        .as_array()
        .expect("missing broker ingress from rules");
    assert_eq!(
        broker_policy["spec"]["ingress"][0]["ports"],
        json!([{"port": 4222, "protocol": "TCP"}])
    );

    let mut failures = Vec::new();
    for (role, release, namespace) in [
        ("portal", "forge-portal", "mission-control"),
        ("mcp", "forge-mcp", "mission-control"),
        ("source-agent", "forge-source-agent", "mission-control"),
        ("pg-proxy", "forge-pg-proxy", "database"),
    ] {
        let overlay = format!("forge-{role}.yaml");
        let docs = render_docs(
            &render,
            HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: "forge-runtime".into(),
                values_files: vec![env_dir.join(&overlay)],
                set_values: BTreeMap::from([("ownedRelease.stager.enabled".into(), "true".into())]),
                set_string_values: BTreeMap::from([
                    (
                        "ownedRelease.stager.dispatchOrigin".into(),
                        "http://192.168.4.162:18083".into(),
                    ),
                    (
                        "ownedRelease.stager.dispatchSecret".into(),
                        "forge-service-stager-dispatch".into(),
                    ),
                    (
                        "ownedRelease.stager.natsSecret".into(),
                        format!("forge-jetstream-release-{role}"),
                    ),
                ]),
            },
        );
        let deploy = docs
            .iter()
            .find(|doc| doc["kind"] == "Deployment" && doc["metadata"]["name"] == release)
            .expect("missing runtime Deployment");
        let pod_labels = deploy["spec"]["template"]["metadata"]["labels"]
            .as_object()
            .expect("missing pod labels");
        assert_eq!(
            pod_labels.get("forge.thedevex.com/jetstream-client"),
            Some(&json!("true")),
            "{overlay} must label stager-enabled pod as jetstream-client"
        );

        // Verify broker ingress admits this cross-namespace runtime stager pod specifically.
        let expected_broker_peer = json!({
            "namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": namespace}},
            "podSelector": {
                "matchLabels": {
                    "app.kubernetes.io/name": release,
                    "forge.thedevex.com/role": role,
                    "forge.thedevex.com/jetstream-client": "true"
                }
            }
        });
        if !broker_from.contains(&expected_broker_peer) {
            failures.push(format!(
                "forge-jetstream-isolation missing cross-namespace runtime stager ingress peer for {namespace}/{release} (role={role})"
            ));
        }

        // Verify the runtime NetworkPolicy has ONLY the 3 required egress rules (JetStream, DNS, runner-dispatch).
        let policy_name = format!("{release}-runtime");
        let policy = docs
            .iter()
            .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == policy_name)
            .unwrap_or_else(|| panic!("missing {policy_name}"));
        let egress = policy["spec"]["egress"]
            .as_array()
            .expect("missing egress array");
        assert_eq!(
            egress.len(),
            3,
            "{policy_name} must declare exactly 3 egress rules (JetStream, kube-dns, runner-dispatch), got: {egress:?}"
        );
        assert_eq!(
            egress[0],
            json!({
                "to": [{
                    "namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "cicd"}},
                    "podSelector": {"matchLabels": {"app.kubernetes.io/name": "forge-jetstream"}}
                }],
                "ports": [{"protocol": "TCP", "port": 4222}]
            })
        );
        assert_eq!(
            egress[1],
            json!({
                "to": [{
                    "namespaceSelector": {"matchLabels": {"kubernetes.io/metadata.name": "kube-system"}},
                    "podSelector": {"matchLabels": {"k8s-app": "kube-dns"}}
                }],
                "ports": [
                    {"protocol": "UDP", "port": 53},
                    {"protocol": "TCP", "port": 53}
                ]
            })
        );
        assert_eq!(
            egress[2],
            json!({
                "to": [{"ipBlock": {"cidr": "192.168.4.162/32"}}],
                "ports": [{"protocol": "TCP", "port": 18083}]
            })
        );
    }

    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
