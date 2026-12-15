//! Static and Helm-rendered contract checks for `forge-cargo-target-gc` and unified
//! `forge-agent-coverage` target cache hygiene.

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
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    std::fs::canonicalize(&raw).expect("canonicalize repo root")
}

#[test]
fn checked_in_forge_cargo_target_gc_chart_satisfies_static_contracts_and_has_no_shell_scripts() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let chart = k8s_root.join("charts/forge-cargo-target-gc");
    assert!(chart.join("Chart.yaml").is_file());
    assert!(chart.join("values.yaml").is_file());
    assert!(chart.join("templates/cronjob.yaml").is_file());
    assert!(chart.join("templates/networkpolicy.yaml").is_file());
    assert!(chart.join("templates/NOTES.txt").is_file());

    let mc_values_path = k8s_root.join("environments/mission-control/forge-cargo-target-gc.yaml");
    assert!(mc_values_path.is_file());

    for yaml_path in [
        chart.join("Chart.yaml"),
        chart.join("values.yaml"),
        mc_values_path,
    ] {
        let raw = std::fs::read_to_string(&yaml_path).unwrap();
        let without_canonical = raw.replace("localhost/forge-base:latest", "");
        assert!(
            !without_canonical.contains(":latest"),
            "{} uses :latest outside localhost/forge-base:latest",
            yaml_path.display()
        );
        assert!(
            !raw.contains("@sha256:"),
            "{} must not pin an image digest",
            yaml_path.display()
        );
        let parsed: serde_yaml_ng::Value = serde_yaml_ng::from_str(&raw).unwrap();
        assert!(parsed.is_mapping());
    }

    let values_raw = std::fs::read_to_string(chart.join("values.yaml")).unwrap();
    assert!(values_raw.contains("automountServiceAccountToken: false"));
    assert!(values_raw.contains("readOnlyRootFilesystem: true"));
    assert!(values_raw.contains("distributionClaim: forge-main-binaries"));

    let cronjob_tpl = std::fs::read_to_string(chart.join("templates/cronjob.yaml")).unwrap();
    assert!(cronjob_tpl.contains("concurrencyPolicy: Forbid"));
    assert!(cronjob_tpl.contains("reap-cargo-targets"));
    assert!(!cronjob_tpl.contains("/bin/sh"));
    assert!(!cronjob_tpl.contains("/bin/bash"));

    let coverage_tpl =
        std::fs::read_to_string(k8s_root.join("charts/forge-agent-coverage/templates/job.yaml"))
            .unwrap();
    assert!(
        !coverage_tpl.contains("target/%s"),
        "forge-agent-coverage must unify CARGO_TARGET_DIR onto /workspace/coverage/target"
    );
    assert!(coverage_tpl.contains("clean-test-binaries"));
    assert!(coverage_tpl.contains("clean-instrumented-target"));

    // Confirm zero .sh files inside forge-cargo-target-gc.
    let mut stack = vec![chart];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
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
fn forge_cargo_target_gc_renders_isolated_per_agent_reaper_cronjob_and_rejects_bad_inputs() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let base_input = HelmTemplateInput {
        release: "forge-cargo-target-gc".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-cargo-target-gc".into(),
        values_files: vec![k8s_root.join("environments/mission-control/forge-cargo-target-gc.yaml")],
        set_values: BTreeMap::new(),
        set_string_values: BTreeMap::new(),
    };

    let out = render.run(base_input.clone()).unwrap();
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    assert_eq!(docs.len(), 2);

    let cron = docs.iter().find(|d| d["kind"] == "CronJob").unwrap();
    assert_eq!(cron["spec"]["concurrencyPolicy"], "Forbid");
    assert_eq!(
        cron["spec"]["jobTemplate"]["spec"]["activeDeadlineSeconds"],
        900
    );
    assert_eq!(
        cron["spec"]["jobTemplate"]["spec"]["ttlSecondsAfterFinished"],
        3600
    );
    let pod = &cron["spec"]["jobTemplate"]["spec"]["template"]["spec"];
    assert_eq!(pod["automountServiceAccountToken"], false);
    assert_eq!(
        pod["nodeSelector"]["kubernetes.io/hostname"],
        "mission-control"
    );
    let reaper_vol = pod["volumes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "reaper-bin")
        .unwrap();
    assert_eq!(reaper_vol["emptyDir"]["sizeLimit"], "128Mi");

    let init = pod["initContainers"].as_array().unwrap();
    assert_eq!(init[0]["name"], "stage-reaper");
    assert_eq!(init.len(), 1 + 4 * 2);

    for agent in ["codex", "grok", "agy", "muse"] {
        let homelab_step = init
            .iter()
            .find(|c| c["name"] == format!("reap-{agent}-homelab"))
            .unwrap();
        assert_eq!(
            homelab_step["securityContext"]["readOnlyRootFilesystem"],
            true
        );
        assert_eq!(homelab_step["resources"]["limits"]["memory"], "512Mi");
        assert_eq!(homelab_step["resources"]["limits"]["cpu"], "1000m");
        if agent == "muse" {
            assert_eq!(homelab_step["securityContext"]["runAsUser"], 0);
        } else {
            assert_eq!(homelab_step["securityContext"]["runAsUser"], 1000);
            assert_eq!(homelab_step["securityContext"]["runAsNonRoot"], true);
        }
        let coverage_step = init
            .iter()
            .find(|c| c["name"] == format!("reap-{agent}-coverage"))
            .unwrap();
        assert_eq!(coverage_step["resources"]["limits"]["memory"], "512Mi");
        assert_eq!(coverage_step["resources"]["limits"]["cpu"], "1000m");
    }

    let netpol = docs.iter().find(|d| d["kind"] == "NetworkPolicy").unwrap();
    assert_eq!(netpol["spec"]["ingress"], serde_json::json!([]));
    assert_eq!(netpol["spec"]["egress"], serde_json::json!([]));

    // Reject wrong namespace, non-local :latest, and any digest pin.
    // localhost/forge-base:latest is the one permitted mutable tag.
    assert!(render
        .run(HelmTemplateInput {
            namespace: "default".into(),
            ..base_input.clone()
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [("image".into(), "localhost/forge-base:latest".into())].into(),
            ..base_input.clone()
        })
        .is_ok());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [("image".into(), "docker.io/library/rust:latest".into())].into(),
            ..base_input.clone()
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [(
                "image".into(),
                format!("localhost/forge-base@sha256:{}", "b".repeat(64)),
            )]
            .into(),
            ..base_input
        })
        .is_err());
}
