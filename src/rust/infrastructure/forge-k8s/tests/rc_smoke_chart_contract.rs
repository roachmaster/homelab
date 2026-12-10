//! Static and Helm-rendered contract checks for `charts/forge-rc-smoke`
//! (unified air-gapped embedded PostgreSQL 16 + NATS 2.15.3 JetStream RC smoke Job).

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

const NATS_ROLES: &[&str] = &[
    "admin",
    "publisher",
    "worker",
    "workspace-codex",
    "workspace-agy",
    "workspace-grok",
    "workspace-muse",
    "release-portal",
    "release-mcp",
    "release-source-agent",
    "release-ci",
    "release-pg-proxy",
];

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

#[test]
fn checked_in_forge_rc_smoke_chart_satisfies_static_contracts_and_has_no_shell_scripts() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let chart = k8s_root.join("charts/forge-rc-smoke");
    for rel in [
        "Chart.yaml",
        "values.yaml",
        "templates/networkpolicy.yaml",
        "templates/broker-config.yaml",
        "templates/job.yaml",
        "templates/NOTES.txt",
    ] {
        assert!(
            chart.join(rel).is_file(),
            "missing forge-rc-smoke file: {rel}"
        );
    }

    for yaml_path in [chart.join("Chart.yaml"), chart.join("values.yaml")] {
        let raw = fs::read_to_string(&yaml_path).unwrap();
        let without_canonical = raw.replace("localhost/forge-base:latest", "");
        assert!(
            !without_canonical.contains(":latest"),
            "{} uses :latest outside localhost/forge-base:latest",
            yaml_path.display()
        );
        assert!(!raw.contains("@sha256:"));
        let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
        assert!(parsed.is_mapping());
    }

    let values_raw = fs::read_to_string(chart.join("values.yaml")).unwrap();
    assert!(values_raw.contains("docker.io/postgres:16.16-bookworm"));
    assert!(values_raw.contains("docker.io/library/nats:2.15.3-alpine"));
    assert!(values_raw.contains("localhost/forge-base:latest"));
    assert!(values_raw.contains("enableJetstreamSidecar: true"));
    assert!(values_raw.contains("ttlSecondsAfterFinished: 3600"));

    let broker_tpl = fs::read_to_string(chart.join("templates/broker-config.yaml")).unwrap();
    assert!(broker_tpl.contains("listen: \"127.0.0.1:4222\""));
    assert!(broker_tpl.contains("http: \"127.0.0.1:8222\""));
    assert!(broker_tpl.contains("FORGE_TASK_ADVISORIES"));
    assert!(!broker_tpl.contains("/bin/sh"));
    assert!(!broker_tpl.contains("/bin/bash"));

    let job_tpl = fs::read_to_string(chart.join("templates/job.yaml")).unwrap();
    for expected in [
        "backoffLimit: 0",
        "automountServiceAccountToken: false",
        "readOnlyRootFilesystem: true",
        "listen_addresses=",
        "/run/postgresql",
        "sql-provision",
        "sql-preflight",
        "sql-apply-first",
        "sql-apply-idempotent",
        "sql-verify-runner-privileges",
        "sql-verify-transcript-smoke",
        "rc_external_sql_and_saga",
        "rc_external_nats_and_db_flows",
    ] {
        assert!(
            job_tpl.contains(expected),
            "job.yaml missing expected contract snippet: {expected}"
        );
    }
    assert!(!job_tpl.contains("/bin/sh"));
    assert!(!job_tpl.contains("/bin/bash"));

    let mut stack = vec![chart];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                assert_ne!(p.extension().and_then(|e| e.to_str()), Some("sh"));
            }
        }
    }
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn forge_rc_smoke_renders_dual_sidecar_and_db_only_modes_and_rejects_bad_inputs() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));

    let base_strings: BTreeMap<String, String> = [
        ("sourceCommit".into(), "d".repeat(40)),
        ("sourcePath".into(), "/mnt/data/rc/homelab".into()),
    ]
    .into();

    let base_input = HelmTemplateInput {
        release: "forge-rc-smoke-01".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-rc-smoke".into(),
        values_files: Vec::new(),
        set_values: BTreeMap::new(),
        set_string_values: base_strings.clone(),
    };

    let out = render.run(base_input.clone()).unwrap();
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    assert_eq!(docs.len(), 4);

    let secret = docs.iter().find(|d| d["kind"] == "Secret").unwrap();
    for role in NATS_ROLES {
        let user_key = format!("{role}-username");
        let pass_key = format!("{role}-password");
        assert_eq!(secret["stringData"][&user_key], *role);
        let pass = secret["stringData"][&pass_key].as_str().unwrap();
        assert_eq!(pass.len(), 48);
    }

    let cm = docs.iter().find(|d| d["kind"] == "ConfigMap").unwrap();
    let conf = cm["data"]["nats-server.conf"].as_str().unwrap();
    assert!(conf.contains("listen: \"127.0.0.1:4222\""));
    assert!(conf.contains("_INBOX.FORGE.RELEASE.PG-PROXY.>"));
    assert!(conf.contains("$FORGE_JS_RELEASE_PG_PROXY_PASSWORD"));

    let netpol = docs.iter().find(|d| d["kind"] == "NetworkPolicy").unwrap();
    assert_eq!(netpol["spec"]["ingress"], serde_json::json!([]));
    assert_eq!(netpol["spec"]["egress"], serde_json::json!([]));

    let job = docs.iter().find(|d| d["kind"] == "Job").unwrap();
    assert_eq!(job["spec"]["backoffLimit"], 0);
    assert_eq!(job["spec"]["ttlSecondsAfterFinished"], 3600);
    let pod = &job["spec"]["template"]["spec"];
    assert_eq!(pod["automountServiceAccountToken"], false);
    let inits = pod["initContainers"].as_array().unwrap();
    assert_eq!(inits.len(), 10);
    assert_eq!(inits[1]["name"], "postgres");
    assert_eq!(inits[1]["restartPolicy"], "Always");
    assert_eq!(inits[2]["name"], "nats");
    assert_eq!(inits[2]["restartPolicy"], "Always");

    let runner = &pod["containers"][0];
    assert_eq!(runner["name"], "rc-driver-and-harness-smoke");
    let args: Vec<&str> = runner["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(args.contains(&"test-doubles,jetstream"));
    assert!(args.contains(&"rc_external_sql_and_saga"));
    assert!(args.contains(&"rc_external_nats_and_db_flows"));

    // DB-only mode omits Secret, ConfigMap, NATS sidecar, and live NATS test target.
    let db_only = render
        .run(HelmTemplateInput {
            namespace: "forge-rc-smoke-dbonly-fixture".into(),
            set_values: [("enableJetstreamSidecar".into(), "false".into())].into(),
            ..base_input.clone()
        })
        .unwrap();
    let db_docs: Vec<Value> = parse_rendered_documents(&db_only.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    assert_eq!(db_docs.len(), 2);
    let db_job = db_docs.iter().find(|d| d["kind"] == "Job").unwrap();
    let db_inits = db_job["spec"]["template"]["spec"]["initContainers"]
        .as_array()
        .unwrap();
    assert_eq!(db_inits.len(), 9);
    assert!(db_inits.iter().all(|c| c["name"] != "nats"));

    // Prebuilt binary mode stages /runtime/rc-smoke-runner.
    let mut prebuilt_strings = base_strings.clone();
    prebuilt_strings.insert(
        "smokeBinaryPath".into(),
        "/mnt/data/rc/rc-smoke-bin".into(),
    );
    let prebuilt = render
        .run(HelmTemplateInput {
            set_string_values: prebuilt_strings,
            ..base_input.clone()
        })
        .unwrap();
    let pb_docs: Vec<Value> = parse_rendered_documents(&prebuilt.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    let pb_job = pb_docs.iter().find(|d| d["kind"] == "Job").unwrap();
    let pb_runner = &pb_job["spec"]["template"]["spec"]["containers"][0];
    assert_eq!(pb_runner["command"][0], "/runtime/rc-smoke-runner");

    // Negative guards.
    assert!(render
        .run(HelmTemplateInput {
            namespace: "default".into(),
            ..base_input.clone()
        })
        .is_err());

    for (key, bad_val) in [
        ("sourceCommit", "abc123"),
        ("sourcePath", "relative/path"),
        ("smokeBinaryPath", "relative/bin"),
        ("databaseImage", "docker.io/postgres:latest"),
        ("brokerImage", "docker.io/library/nats:latest"),
        ("runtimeImage", "docker.io/library/rust:latest"),
    ] {
        let mut bad_strings = base_strings.clone();
        bad_strings.insert(key.into(), bad_val.into());
        assert!(
            render
                .run(HelmTemplateInput {
                    set_string_values: bad_strings,
                    ..base_input.clone()
                })
                .is_err(),
            "expected render rejection for {key}={bad_val}"
        );
    }

    let mut canonical_runtime = base_strings.clone();
    canonical_runtime.insert("runtimeImage".into(), "localhost/forge-base:latest".into());
    assert!(
        render
            .run(HelmTemplateInput {
                set_string_values: canonical_runtime,
                ..base_input.clone()
            })
            .is_ok(),
        "localhost/forge-base:latest must render"
    );
    let mut digested_runtime = base_strings;
    digested_runtime.insert(
        "runtimeImage".into(),
        format!("localhost/forge-base:latest@sha256:{}", "e".repeat(64)),
    );
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: digested_runtime,
            ..base_input
        })
        .is_err());
}
