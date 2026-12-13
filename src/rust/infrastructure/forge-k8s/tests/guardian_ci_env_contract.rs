//! Helm-rendered contract checks pinning `forge-branch-guardian`'s Order-2 CI
//! environment wiring (`FORGE_CI_DISPATCH_URL` and `FORGE_CI_DISPATCH_TOKEN_FILE`)
//! against the rendered host dispatch Service and dedicated read-only Secret mount.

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

const CI_RELEASE: &str = "forge-ci-planner";
const HOST_DISPATCH_SERVICE: &str = "forge-ci-host-dispatch";
const HOST_DISPATCH_PORT: u16 = 18092;
const CI_NAMESPACE: &str = "cicd";
const GUARDIAN_RELEASE: &str = "forge-branch-guardian";
const GUARDIAN_NAMESPACE: &str = "cicd";
const EXPECTED_CI_TOKEN_MOUNT_PATH: &str = "/run/forge-guardian-ci-dispatch";
const EXPECTED_CI_TOKEN_FILE: &str = "/run/forge-guardian-ci-dispatch/token";
const EXPECTED_CI_DISPATCH_PATH: &str = "/forge/v1/dispatch";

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
    let out = task
        .run(input)
        .expect("Helm template render for forge-runtime must succeed");
    parse_rendered_documents(&out.manifest_yaml)
        .expect("rendered YAML documents must parse")
        .into_iter()
        .map(|doc| serde_json::to_value(doc).expect("convert rendered YAML doc to JSON"))
        .collect()
}

fn extract_ci_service_address(ci_docs: &[Value]) -> (&str, u16) {
    let resource = |kind: &str| {
        ci_docs
            .iter()
            .find(|doc| doc["kind"] == kind && doc["metadata"]["name"] == HOST_DISPATCH_SERVICE)
            .unwrap_or_else(|| panic!("missing host dispatch {kind}"))
    };
    let service = resource("Service");
    let endpoints = resource("Endpoints");
    assert_eq!(service["metadata"]["namespace"], CI_NAMESPACE);
    assert_eq!(endpoints["metadata"]["namespace"], CI_NAMESPACE);
    assert_eq!(service["spec"]["type"], "ClusterIP");
    assert!(service["spec"]["selector"].is_null());
    let port = &service["spec"]["ports"][0];
    assert_eq!(port["port"], HOST_DISPATCH_PORT);
    assert_eq!(port["targetPort"], port["port"]);
    let subset = &endpoints["subsets"][0];
    assert_eq!(subset["addresses"][0]["ip"], "192.168.4.162");
    assert_eq!(subset["ports"][0]["port"], port["port"]);

    (
        service["metadata"]["name"].as_str().unwrap(),
        port["port"].as_u64().unwrap().try_into().unwrap(),
    )
}

fn assert_order2_network_policy(
    docs: &[Value],
    release: &str,
    direction: &str,
    peer: &str,
    expected_peer: Value,
) {
    let name = format!("{release}-runtime");
    let policy = docs
        .iter()
        .find(|doc| doc["kind"] == "NetworkPolicy" && doc["metadata"]["name"] == name)
        .expect("missing runtime network policy");
    let spec = &policy["spec"];
    assert_eq!(
        spec["podSelector"]["matchLabels"]["app.kubernetes.io/name"],
        release
    );
    assert!(
        spec[direction].as_array().unwrap().iter().any(|rule| {
            rule[peer].as_array().unwrap().contains(&expected_peer)
                && rule["ports"].as_array().unwrap().iter().any(|port| {
                    port["protocol"] == "TCP" && port["port"] == HOST_DISPATCH_PORT
                })
        }),
        "{name} lacks the Order-2 {direction} rule"
    );
}

fn assert_guardian_ci_wiring(
    guardian_docs: &[Value],
    expected_ci_service: &str,
    expected_ci_namespace: &str,
    expected_ci_port: u16,
    expected_secret: &str,
) -> Result<(), String> {
    let deploy = guardian_docs
        .iter()
        .find(|d| d["kind"] == "Deployment" && d["metadata"]["name"] == GUARDIAN_RELEASE)
        .ok_or_else(|| "missing forge-branch-guardian Deployment".to_owned())?;
    let pod = &deploy["spec"]["template"]["spec"];
    let forge = pod["containers"]
        .as_array()
        .and_then(|cs| cs.iter().find(|c| c["name"] == "forge"))
        .ok_or_else(|| "missing forge container in guardian Deployment".to_owned())?;
    let envs = forge["env"]
        .as_array()
        .ok_or_else(|| "guardian forge container missing env array".to_owned())?;

    let env_value = |name: &str| -> Option<&str> {
        envs.iter()
            .find(|entry| entry["name"].as_str() == Some(name))
            .and_then(|entry| entry["value"].as_str())
    };

    let ci_url = env_value("FORGE_CI_DISPATCH_URL")
        .ok_or_else(|| "missing FORGE_CI_DISPATCH_URL in guardian container env".to_owned())?;
    let expected_url = format!(
        "http://{expected_ci_service}.{expected_ci_namespace}.svc.cluster.local:{expected_ci_port}{EXPECTED_CI_DISPATCH_PATH}"
    );
    if ci_url != expected_url {
        return Err(format!(
            "FORGE_CI_DISPATCH_URL mismatch: expected `{expected_url}`, got `{ci_url}`"
        ));
    }

    let ci_token_file = env_value("FORGE_CI_DISPATCH_TOKEN_FILE").ok_or_else(|| {
        "missing FORGE_CI_DISPATCH_TOKEN_FILE in guardian container env".to_owned()
    })?;
    if ci_token_file != EXPECTED_CI_TOKEN_FILE {
        return Err(format!(
            "FORGE_CI_DISPATCH_TOKEN_FILE mismatch: expected `{EXPECTED_CI_TOKEN_FILE}`, got `{ci_token_file}`"
        ));
    }

    let mounts = forge["volumeMounts"]
        .as_array()
        .ok_or_else(|| "guardian forge container missing volumeMounts".to_owned())?;
    let token_mount = mounts
        .iter()
        .find(|m| m["mountPath"].as_str() == Some(EXPECTED_CI_TOKEN_MOUNT_PATH))
        .ok_or_else(|| {
            format!("missing read-only volumeMount for {EXPECTED_CI_TOKEN_MOUNT_PATH}")
        })?;
    if token_mount["readOnly"].as_bool() != Some(true) {
        return Err("guardian CI dispatch Secret mount must be readOnly: true".to_owned());
    }
    let volume_name = token_mount["name"]
        .as_str()
        .ok_or_else(|| "guardian CI dispatch volumeMount missing name".to_owned())?;

    let volumes = pod["volumes"]
        .as_array()
        .ok_or_else(|| "guardian pod spec missing volumes".to_owned())?;
    let token_vol = volumes
        .iter()
        .find(|v| v["name"].as_str() == Some(volume_name))
        .ok_or_else(|| format!("missing pod volume `{volume_name}` for CI dispatch Secret"))?;
    let secret_name = token_vol["secret"]["secretName"]
        .as_str()
        .ok_or_else(|| format!("volume `{volume_name}` must be backed by a Secret"))?;
    if secret_name != expected_secret {
        return Err(format!(
            "guardian CI dispatch Secret mismatch: expected `{expected_secret}`, got `{secret_name}`"
        ));
    }
    let mode = &token_vol["secret"]["defaultMode"];
    if mode.as_str() != Some("0440") && mode.as_u64() != Some(0o440) {
        return Err(format!(
            "guardian CI dispatch Secret volume must use defaultMode 0440, got {mode}"
        ));
    }
    let has_token_item = token_vol["secret"]["items"]
        .as_array()
        .is_some_and(|items| {
            items
                .iter()
                .any(|i| i["key"].as_str() == Some("token") && i["path"].as_str() == Some("token"))
        });
    if !has_token_item {
        return Err(
            "guardian CI dispatch Secret volume must project key `token` to `token`".into(),
        );
    }

    Ok(())
}

#[test]
fn guardian_overlay_wires_ci_dispatch_env_matching_rendered_ci_service() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let ci_overlay = env_dir.join("forge-ci.yaml");
    let guardian_overlay = env_dir.join("forge-branch-guardian.yaml");

    let ci_values: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&fs::read_to_string(&ci_overlay).unwrap()).unwrap();
    let guardian_values: serde_yaml_ng::Value =
        serde_yaml_ng::from_str(&fs::read_to_string(&guardian_overlay).unwrap()).unwrap();
    let ci_declared_secret = ci_values["ci"]["guardianDispatchSecret"]
        .as_str()
        .expect("forge-ci.yaml must declare ci.guardianDispatchSecret");
    let guardian_declared_secret = guardian_values["guardian"]["ciDispatchCredentialsSecret"]
        .as_str()
        .expect("forge-branch-guardian.yaml must declare guardian.ciDispatchCredentialsSecret");
    assert_eq!(
        guardian_declared_secret, ci_declared_secret,
        "guardian and CI overlays must agree on the dedicated CI dispatch Secret name"
    );

    let render = helm_render_task();
    let ci_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: CI_RELEASE.into(),
            namespace: CI_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![ci_overlay],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );
    let planner_config = ci_docs
        .iter()
        .find(|doc| doc["kind"] == "ConfigMap" && doc["metadata"]["name"] == CI_RELEASE)
        .expect("missing planner ConfigMap");
    let planner: Value =
        serde_json::from_str(planner_config["data"]["config.json"].as_str().unwrap()).unwrap();
    assert_eq!(planner["mode"], "planning");
    assert_eq!(planner["bind_addr"], "127.0.0.1:8792");
    assert_eq!(planner["token_file"], "/opt/forge/private/operator.token");
    assert!(planner["order2_command"].is_null());

    let (ci_service_name, ci_service_port) = extract_ci_service_address(&ci_docs);

    let guardian_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: GUARDIAN_RELEASE.into(),
            namespace: GUARDIAN_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![guardian_overlay.clone()],
            set_values: BTreeMap::new(),
            set_string_values: BTreeMap::new(),
        },
    );
    assert_guardian_ci_wiring(
        &guardian_docs,
        ci_service_name,
        CI_NAMESPACE,
        ci_service_port,
        ci_declared_secret,
    )
    .unwrap_or_else(|err| panic!("guardian CI env contract failed: {err}"));

    assert_order2_network_policy(
        &ci_docs,
        CI_RELEASE,
        "ingress",
        "from",
        serde_json::json!({"podSelector": {"matchLabels": {
            "forge.thedevex.com/role": "branch-guardian"
        }}}),
    );
    assert_order2_network_policy(
        &guardian_docs,
        GUARDIAN_RELEASE,
        "egress",
        "to",
        serde_json::json!({"ipBlock": {"cidr": "192.168.4.162/32"}}),
    );

    // Prove URL and Secret are templated from overlay values rather than hardcoded literals.
    let templated_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: GUARDIAN_RELEASE.into(),
            namespace: GUARDIAN_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![guardian_overlay],
            set_values: [("guardian.ciServicePort".into(), "9792".into())].into(),
            set_string_values: [
                ("guardian.ciServiceName".into(), "forge-ci-alt".into()),
                ("guardian.ciServiceNamespace".into(), "cicd-alt".into()),
                (
                    "guardian.ciDispatchCredentialsSecret".into(),
                    "forge-branch-guardian-ci-alt".into(),
                ),
            ]
            .into(),
        },
    );
    assert_guardian_ci_wiring(
        &templated_docs,
        "forge-ci-alt",
        "cicd-alt",
        9792,
        "forge-branch-guardian-ci-alt",
    )
    .expect("guardian CI wiring must template URL and Secret from overlay values");
}

#[test]
fn guardian_ci_contract_rejects_missing_env_vars_or_service_drift() {
    let env_dir = repo_root().join("src/resources/deploy/k8s/environments/mission-control");
    let guardian_overlay = env_dir.join("forge-branch-guardian.yaml");
    let render = helm_render_task();

    let missing_url_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: GUARDIAN_RELEASE.into(),
            namespace: GUARDIAN_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![guardian_overlay.clone()],
            set_values: BTreeMap::new(),
            set_string_values: [("guardian.ciServiceName".into(), String::new())].into(),
        },
    );
    let url_err = assert_guardian_ci_wiring(
        &missing_url_docs,
        HOST_DISPATCH_SERVICE,
        CI_NAMESPACE,
        HOST_DISPATCH_PORT,
        "forge-branch-guardian-ci-dispatch",
    )
    .expect_err("contract must fail when FORGE_CI_DISPATCH_URL disappears");
    assert!(url_err.contains("FORGE_CI_DISPATCH_URL"), "{url_err}");

    let missing_token_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: GUARDIAN_RELEASE.into(),
            namespace: GUARDIAN_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![guardian_overlay.clone()],
            set_values: BTreeMap::new(),
            set_string_values: [("guardian.ciDispatchCredentialsSecret".into(), String::new())]
                .into(),
        },
    );
    let token_err = assert_guardian_ci_wiring(
        &missing_token_docs,
        HOST_DISPATCH_SERVICE,
        CI_NAMESPACE,
        HOST_DISPATCH_PORT,
        "forge-branch-guardian-ci-dispatch",
    )
    .expect_err("contract must fail when FORGE_CI_DISPATCH_TOKEN_FILE disappears");
    assert!(
        token_err.contains("FORGE_CI_DISPATCH_TOKEN_FILE"),
        "{token_err}"
    );

    let drifted_service_docs = render_docs(
        &render,
        HelmTemplateInput {
            release: GUARDIAN_RELEASE.into(),
            namespace: GUARDIAN_NAMESPACE.into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![guardian_overlay],
            set_values: [("guardian.ciServicePort".into(), "8792".into())].into(),
            set_string_values: [("guardian.ciServiceName".into(), CI_RELEASE.into())].into(),
        },
    );
    let drift_err = assert_guardian_ci_wiring(
        &drifted_service_docs,
        HOST_DISPATCH_SERVICE,
        CI_NAMESPACE,
        HOST_DISPATCH_PORT,
        "forge-branch-guardian-ci-dispatch",
    )
    .expect_err("contract must fail when URL service name drifts from rendered CI Service");
    assert!(
        drift_err.contains("FORGE_CI_DISPATCH_URL mismatch"),
        "{drift_err}"
    );
}
