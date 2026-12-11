//! Static and Helm-rendered contract tests for `charts/forge-rc-sql-smoke`:
//! air-gapped embedded `postgres:16.16-bookworm` Unix-socket sidecar, full SQL
//! preflight/double-apply/verify pipeline, and fail-closed Rust saga execution.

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

#[test]
fn rc_sql_smoke_chart_satisfies_static_airgapped_socket_and_hygiene_contracts() {
    let root = repo_root();
    let chart = root.join("src/resources/deploy/k8s/charts/forge-rc-sql-smoke");
    for rel in [
        "Chart.yaml",
        "values.yaml",
        "templates/job.yaml",
        "templates/networkpolicy.yaml",
        "templates/NOTES.txt",
    ] {
        assert!(
            chart.join(rel).is_file(),
            "missing forge-rc-sql-smoke file: {rel}"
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
    assert!(values_raw.contains("databaseImage: docker.io/postgres:16.16-bookworm"));
    assert!(values_raw.contains("runtimeImage: localhost/forge-base:latest"));
    assert!(values_raw.contains("ttlSecondsAfterFinished: 3600"));

    let netpol_raw = fs::read_to_string(chart.join("templates/networkpolicy.yaml")).unwrap();
    assert!(netpol_raw.contains("ingress: []"));
    assert!(netpol_raw.contains("egress: []"));

    let job_raw = fs::read_to_string(chart.join("templates/job.yaml")).unwrap();
    assert!(!job_raw.contains("/bin/sh"));
    assert!(!job_raw.contains("/bin/bash"));
    assert!(job_raw.contains("restartPolicy: Always"));
    assert!(job_raw.contains("listen_addresses="));
    assert!(job_raw.contains("/run/postgresql"));
    assert!(job_raw.contains("FORGE_RC_SMOKE"));
    assert!(job_raw.contains("rc_external_sql_and_saga"));

    let sql_root = root.join("src/resources/deploy/mission-control/sql");
    for sql_rel in [
        "provision.sql",
        "apply.sql",
        "management/grant-runner.sql",
        "management/verify.sql",
        "management/verify-runner-privileges.sql",
        "tests/schema.sql",
    ] {
        assert!(
            sql_root.join(sql_rel).is_file(),
            "missing SQL script referenced by forge-rc-sql-smoke: {sql_rel}"
        );
        assert!(
            job_raw.contains(sql_rel),
            "job.yaml must execute {sql_rel}"
        );
    }
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn helm_renders_rc_sql_smoke_in_offline_cargo_and_prebuilt_binary_modes() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));

    let base_set: BTreeMap<String, String> = [
        ("sourceCommit".into(), "d".repeat(40)),
        (
            "sourcePath".into(),
            "/mnt/data/homelab-build/rc-smoke-01/source".into(),
        ),
    ]
    .into();

    let base_input = HelmTemplateInput {
        release: "forge-rc-sql-smoke-01".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-rc-sql-smoke".into(),
        values_files: Vec::new(),
        set_values: BTreeMap::new(),
        set_string_values: base_set.clone(),
    };

    let out = render.run(base_input.clone()).unwrap();
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    assert_eq!(docs.len(), 2);

    let netpol = docs.iter().find(|d| d["kind"] == "NetworkPolicy").unwrap();
    assert_eq!(netpol["spec"]["ingress"], serde_json::json!([]));
    assert_eq!(netpol["spec"]["egress"], serde_json::json!([]));

    let job = docs.iter().find(|d| d["kind"] == "Job").unwrap();
    assert_eq!(job["spec"]["backoffLimit"], 0);
    assert_eq!(job["spec"]["ttlSecondsAfterFinished"], 3600);

    let pod = &job["spec"]["template"]["spec"];
    assert_eq!(pod["automountServiceAccountToken"], false);
    assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
    assert_eq!(pod["securityContext"]["fsGroup"], 1000);

    let inits = pod["initContainers"].as_array().unwrap();
    let init_names: Vec<&str> = inits
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        init_names,
        vec![
            "init-pgdata",
            "postgres",
            "sql-provision",
            "sql-preflight",
            "sql-apply-first",
            "sql-apply-idempotent",
            "sql-verify-runner-privileges",
            "sql-verify-transcript-smoke",
            "prepare-cargo-scratch",
        ]
    );
    assert_eq!(inits[1]["restartPolicy"], "Always");
    for c in inits {
        assert_eq!(c["securityContext"]["readOnlyRootFilesystem"], true);
        assert_eq!(c["securityContext"]["allowPrivilegeEscalation"], false);
    }

    let main_container = &pod["containers"][0];
    assert_eq!(main_container["name"], "rc-saga-smoke");
    assert_eq!(main_container["command"][0], "/forge-rust/bin/cargo");
    assert_eq!(
        main_container["securityContext"]["readOnlyRootFilesystem"],
        true
    );

    // Render prebuilt smokeBinaryPath mode.
    let mut binary_set = base_set.clone();
    binary_set.insert(
        "smokeBinaryPath".into(),
        "/mnt/data/homelab-build/rc-smoke-01/output/rc_external_sql_and_saga".into(),
    );
    let bin_out = render
        .run(HelmTemplateInput {
            set_string_values: binary_set,
            ..base_input.clone()
        })
        .unwrap();
    let bin_docs: Vec<Value> = parse_rendered_documents(&bin_out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    let bin_job = bin_docs.iter().find(|d| d["kind"] == "Job").unwrap();
    let bin_pod = &bin_job["spec"]["template"]["spec"];
    assert_eq!(
        bin_pod["initContainers"].as_array().unwrap().last().unwrap()["name"],
        "stage-smoke-binary"
    );
    assert_eq!(
        bin_pod["containers"][0]["command"][0],
        "/runtime/rc-external-sql-and-saga"
    );

    // Negative admission guards: bad namespace, :latest, @sha256:, bad commit.
    assert!(render
        .run(HelmTemplateInput {
            namespace: "default".into(),
            ..base_input.clone()
        })
        .is_err());
    let mut bad_latest = base_set.clone();
    bad_latest.insert("databaseImage".into(), "docker.io/postgres:latest".into());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: bad_latest,
            ..base_input.clone()
        })
        .is_err());
    let mut bad_sha = base_set.clone();
    bad_sha.insert(
        "runtimeImage".into(),
        format!("localhost/forge-base:v2@sha256:{}", "a".repeat(64)),
    );
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: bad_sha,
            ..base_input.clone()
        })
        .is_err());
    let mut bad_commit = base_set;
    bad_commit.insert("sourceCommit".into(), "not-a-40-hex-commit".into());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: bad_commit,
            ..base_input
        })
        .is_err());
}
