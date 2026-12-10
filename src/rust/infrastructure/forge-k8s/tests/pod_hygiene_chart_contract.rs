//! Static, offline, and Helm-rendered contract checks for `charts/forge-pod-gc`,
//! `revisionHistoryLimit: 2` across all Forge `Deployment` templates, and
//! `ttlSecondsAfterFinished: 3600` across all standalone one-shot Forge `Job` templates.

use forge_clients::process::{boot::Config as ProcessConfig, ProcessService, SystemProcessClient};
use forge_core::command::{validate_descriptors, DescribeCommand};
use forge_core::task::Task;
use forge_k8s::{
    config::K8sConfig,
    describe::K8sCommandCatalog,
    helm::{
        parse::parse_rendered_documents,
        tasks::{HelmTemplateInput, HelmTemplateTask},
    },
    pod_gc::{
        MemoryPodGcKubeClient, ObservedPod, PodGcConfig, PodGcInput, PodGcPhase, PodGcTask,
    },
    port::CliHelmClient,
};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::PathBuf, sync::Arc};

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    fs::canonicalize(&raw).expect("canonicalize repo root")
}

const DEPLOYMENT_TEMPLATES: &[&str] = &[
    "charts/forge-agent-workbench/templates/deployment.yaml",
    "charts/forge-base-smoke/templates/deployment.yaml",
    "charts/forge-hello/templates/deployment.yaml",
    "charts/forge-mcp-postgres/templates/gateway.yaml",
    "charts/forge-native-ci/templates/runtime.yaml",
    "charts/forge-runtime/templates/agent-proxy-smoke.yaml",
    "charts/forge-runtime/templates/runtime.yaml",
    "charts/forge-runtime/templates/workspace-supervisor.yaml",
    "charts/postgres-manager/templates/deployment.yaml",
];

const ONESHOT_JOB_TEMPLATES: &[&str] = &[
    "charts/forge-agent-coverage/templates/implementation.yaml",
    "charts/forge-agent-coverage/templates/job.yaml",
    "charts/forge-mac-egress/templates/job.yaml",
    "charts/forge-mcp-postgres/templates/job.yaml",
    "charts/forge-rc-smoke/templates/job.yaml",
    "charts/forge-rc-sql-smoke/templates/job.yaml",
    "charts/forge-runtime-build/templates/job.yaml",
    "charts/forge-runtime-smoke/templates/ci-build.yaml",
    "charts/forge-runtime-smoke/templates/ci.yaml",
    "charts/postgres-manager/templates/provision.yaml",
];

#[test]
fn checked_in_pod_gc_chart_and_hygiene_templates_satisfy_static_contracts() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let chart = k8s_root.join("charts/forge-pod-gc");
    for rel in [
        "Chart.yaml",
        "values.yaml",
        "templates/cronjob.yaml",
        "templates/rbac.yaml",
        "templates/networkpolicy.yaml",
        "templates/NOTES.txt",
    ] {
        assert!(
            chart.join(rel).is_file(),
            "missing forge-pod-gc file: {rel}"
        );
    }

    let overlay = k8s_root.join("environments/mission-control/forge-pod-gc.yaml");
    assert!(overlay.is_file());

    for yaml_path in [chart.join("Chart.yaml"), chart.join("values.yaml"), overlay] {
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

    let rbac_raw = fs::read_to_string(chart.join("templates/rbac.yaml")).unwrap();
    assert!(!rbac_raw.contains("ClusterRole"));
    assert!(rbac_raw.contains("kind: Role"));
    assert!(rbac_raw.contains("kind: RoleBinding"));

    let cron_raw = fs::read_to_string(chart.join("templates/cronjob.yaml")).unwrap();
    assert!(cron_raw.contains("concurrencyPolicy: Forbid"));
    assert!(cron_raw.contains("/run/forge-pod-gc/forge-pod-gc"));
    assert!(!cron_raw.contains("/bin/sh"));
    assert!(!cron_raw.contains("/bin/bash"));

    for rel in DEPLOYMENT_TEMPLATES {
        let raw = fs::read_to_string(k8s_root.join(rel)).unwrap();
        assert!(
            raw.contains("revisionHistoryLimit:"),
            "{rel} must set revisionHistoryLimit: 2"
        );
    }

    for rel in ONESHOT_JOB_TEMPLATES {
        let raw = fs::read_to_string(k8s_root.join(rel)).unwrap();
        assert!(
            raw.contains("ttlSecondsAfterFinished:"),
            "{rel} must set ttlSecondsAfterFinished: 3600"
        );
    }

    // Lease-fenced supervisor writer Job template must remain governed by supervisor receipts.
    let supervisor_tpl = k8s_root.join("charts/forge-runtime/templates/workspace-supervisor.yaml");
    let supervisor_raw = fs::read_to_string(supervisor_tpl).unwrap();
    assert!(!supervisor_raw.contains("ttlSecondsAfterFinished"));
}

#[test]
fn pod_gc_task_and_catalog_descriptor_operate_offline_without_io() {
    let catalog = K8sCommandCatalog;
    assert!(validate_descriptors(catalog.descriptors()).is_ok());
    assert!(catalog.descriptors().iter().any(|d| d.name == "k3s.pod_gc"));

    let now = 1_800_000_000u64;
    let client = MemoryPodGcKubeClient::new();
    client.seed_namespace(
        "cicd",
        vec![
            ObservedPod {
                namespace: "cicd".into(),
                name: "forge-agy-proxy-smoke-old-rs-init-unknown".into(),
                uid: "uid-stale-1".into(),
                phase: PodGcPhase::Failed,
                reference_unix_secs: Some(now - 115_200),
                is_terminating: false,
                has_workspace_lease: false,
            },
            ObservedPod {
                namespace: "cicd".into(),
                name: "forge-muse-workbench-active".into(),
                uid: "uid-live-1".into(),
                phase: PodGcPhase::Running,
                reference_unix_secs: Some(now - 7_200),
                is_terminating: false,
                has_workspace_lease: false,
            },
            ObservedPod {
                namespace: "cicd".into(),
                name: "forge-ws-lease-recent".into(),
                uid: "uid-lease-1".into(),
                phase: PodGcPhase::Succeeded,
                reference_unix_secs: Some(now - 4_500),
                is_terminating: false,
                has_workspace_lease: true,
            },
        ],
    );

    let task = PodGcTask::new(PodGcConfig::default(), client).unwrap();
    let report = task.run(PodGcInput { now_unix_secs: now }).unwrap();
    assert_eq!(report.scanned_pods, 3);
    assert_eq!(report.active_skipped, 1);
    assert_eq!(report.writer_lease_protected, 1);
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(
        report.candidates[0].name,
        "forge-agy-proxy-smoke-old-rs-init-unknown"
    );
    assert!(report.candidates[0].deleted);
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn helm_renders_forge_pod_gc_and_verifies_deployment_and_job_hygiene_limits() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let env_dir = k8s_root.join("environments/mission-control");
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let render = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));

    let base_pod_gc = HelmTemplateInput {
        release: "forge-pod-gc".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-pod-gc".into(),
        values_files: vec![env_dir.join("forge-pod-gc.yaml")],
        set_values: BTreeMap::new(),
        set_string_values: BTreeMap::new(),
    };
    let out = render.run(base_pod_gc.clone()).unwrap();
    let docs: Vec<Value> = parse_rendered_documents(&out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    // 1 SA + 5 Roles + 5 RoleBindings + 1 NetworkPolicy + 1 CronJob = 13 documents.
    assert_eq!(docs.len(), 13);
    assert!(docs
        .iter()
        .all(|d| d["kind"] != "ClusterRole" && d["kind"] != "ClusterRoleBinding"));

    let roles: Vec<&Value> = docs.iter().filter(|d| d["kind"] == "Role").collect();
    assert_eq!(roles.len(), 5);
    for role in roles {
        assert_eq!(
            role["rules"],
            serde_json::json!([{
                "apiGroups": [""],
                "resources": ["pods"],
                "verbs": ["get", "list", "delete"]
            }])
        );
    }

    let cron = docs.iter().find(|d| d["kind"] == "CronJob").unwrap();
    assert_eq!(cron["spec"]["schedule"], "45 * * * *");
    assert_eq!(cron["spec"]["concurrencyPolicy"], "Forbid");
    assert_eq!(
        cron["spec"]["jobTemplate"]["spec"]["ttlSecondsAfterFinished"],
        3600
    );
    let pod = &cron["spec"]["jobTemplate"]["spec"]["template"]["spec"];
    assert_eq!(pod["automountServiceAccountToken"], false);
    assert_eq!(pod["securityContext"]["runAsUser"], 10083);
    assert_eq!(pod["securityContext"]["runAsNonRoot"], true);
    assert_eq!(pod["initContainers"][0]["name"], "stage-reaper");
    assert_eq!(pod["containers"][0]["name"], "reap-pods");
    assert_eq!(
        pod["containers"][0]["securityContext"]["readOnlyRootFilesystem"],
        true
    );

    // Negative guards on forge-pod-gc.
    assert!(render
        .run(HelmTemplateInput {
            namespace: "default".into(),
            ..base_pod_gc.clone()
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [("image".into(), "localhost/forge-base:latest".into())].into(),
            ..base_pod_gc.clone()
        })
        .is_ok());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [("image".into(), "docker.io/library/rust:latest".into())].into(),
            ..base_pod_gc.clone()
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [(
                "image".into(),
                format!("localhost/forge-base:latest@sha256:{}", "a".repeat(64)),
            )]
            .into(),
            ..base_pod_gc.clone()
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            set_string_values: [(
                "distributionClaim".into(),
                "forge-muse-proxy-smoke-workspace".into(),
            )]
            .into(),
            ..base_pod_gc.clone()
        })
        .is_err());
    assert!(render
        .run(HelmTemplateInput {
            set_values: [("workspaceWriterMinAgeSecs".into(), "1200".into())].into(),
            ..base_pod_gc
        })
        .is_err());

    // Verify revisionHistoryLimit == 2 across rendered Deployments.
    for (release, namespace, chart, files) in [
        (
            "forge-muse-workbench",
            "cicd",
            "forge-agent-workbench",
            vec![env_dir.join("forge-muse-workbench.yaml")],
        ),
        (
            "forge-base-smoke",
            "cicd",
            "forge-base-smoke",
            vec![env_dir.join("forge-base.yaml")],
        ),
        ("forge-hello", "mission-control", "forge-hello", Vec::new()),
        (
            "forge-mcp-postgres",
            "database",
            "forge-mcp-postgres",
            vec![
                env_dir.join("mcp-postgres.yaml"),
                k8s_root.join("examples/mcp-postgres-values.example.yaml"),
            ],
        ),
        (
            "forge-agy-proxy-smoke",
            "cicd",
            "forge-runtime",
            vec![env_dir.join("forge-agy-proxy-smoke.yaml")],
        ),
        (
            "forge-pg-proxy",
            "database",
            "forge-runtime",
            vec![env_dir.join("forge-pg-proxy.yaml")],
        ),
        (
            "forge-workspace-supervisor",
            "cicd",
            "forge-runtime",
            vec![env_dir.join("forge-workspace-supervisor.yaml")],
        ),
        (
            "postgres-manager",
            "database",
            "postgres-manager",
            vec![env_dir.join("postgres-manager.yaml")],
        ),
    ] {
        let rendered = render
            .run(HelmTemplateInput {
                release: release.into(),
                namespace: namespace.into(),
                chart_dir: chart.into(),
                values_files: files,
                set_values: BTreeMap::new(),
                set_string_values: BTreeMap::new(),
            })
            .unwrap_or_else(|e| panic!("render {release}: {e}"));
        let rdocs: Vec<Value> = parse_rendered_documents(&rendered.manifest_yaml)
            .unwrap()
            .into_iter()
            .map(|d| serde_json::to_value(d).unwrap())
            .collect();
        let dep = rdocs.iter().find(|d| d["kind"] == "Deployment").unwrap();
        assert_eq!(
            dep["spec"]["revisionHistoryLimit"], 2,
            "{release} Deployment must have revisionHistoryLimit == 2"
        );
    }

    // Verify ttlSecondsAfterFinished == 3600 on rendered Jobs (including pod-gc build role).
    let build_out = render
        .run(HelmTemplateInput {
            release: "forge-pod-gc-build".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime-build".into(),
            values_files: Vec::new(),
            set_values: BTreeMap::new(),
            set_string_values: [
                ("role".into(), "pod-gc".into()),
                ("workspaceLayout".into(), "peers".into()),
                ("sourceCommit".into(), "a".repeat(40)),
                (
                    "image".into(),
                    "localhost/forge-base:latest".into(),
                ),
                (
                    "sourcePath".into(),
                    "/mnt/data/homelab-build/pod-gc/source".into(),
                ),
                (
                    "outputPath".into(),
                    "/mnt/data/homelab-build/pod-gc/output".into(),
                ),
            ]
            .into(),
        })
        .unwrap();
    let build_docs: Vec<Value> = parse_rendered_documents(&build_out.manifest_yaml)
        .unwrap()
        .into_iter()
        .map(|d| serde_json::to_value(d).unwrap())
        .collect();
    let build_job = build_docs.iter().find(|d| d["kind"] == "Job").unwrap();
    assert_eq!(build_job["spec"]["ttlSecondsAfterFinished"], 3600);
}
