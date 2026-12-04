//! Tier 3 checks for the stateless hello chart and agent proxy smoke workspaces.

use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::boot::Config as ProcessConfig;
use forge_clients::process::{ProcessOps, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::helm::parse::parse_rendered_documents;
use forge_k8s::helm::tasks::{HelmTemplateInput, HelmTemplateTask};
use forge_k8s::port::CliHelmClient;
use forge_k8s::verify::contract::{
    validate_rendered_manifest, HelmContractCheckInput, HelmContractCheckTask,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

fn repo_root() -> PathBuf {
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..");
    std::fs::canonicalize(&raw).expect("canonicalize repo root")
}

#[test]
fn checked_in_forge_hello_chart_satisfies_stateless_contract_and_has_no_shell_scripts() {
    let chart = repo_root().join("deploy/k8s/charts/forge-hello");
    assert!(chart.join("Chart.yaml").is_file());
    assert!(chart.join("values.yaml").is_file());
    assert!(chart.join("templates/deployment.yaml").is_file());
    assert!(chart.join("templates/service.yaml").is_file());
    assert!(chart.join("templates/serviceaccount.yaml").is_file());
    assert!(chart.join("templates/configmap-contract.yaml").is_file());
    assert!(chart.join("templates/networkpolicy.yaml").is_file());
    assert!(chart.join("templates/NOTES.txt").is_file());
    assert!(!chart.join("templates/pvc.yaml").exists());

    let values = std::fs::read_to_string(chart.join("values.yaml")).unwrap();
    assert!(
        !values.contains(":latest"),
        "values.yaml must never use :latest"
    );
    assert!(
        values.contains("automountServiceAccountToken: false"),
        "values.yaml must disable SA token automount"
    );
    assert!(
        values.contains("readOnlyRootFilesystem: true"),
        "values.yaml must require read-only rootfs"
    );
    assert!(values.contains("/healthz") && values.contains("/readyz"));

    // No .sh files anywhere under deploy/k8s.
    let mut stack = vec![repo_root().join("deploy/k8s")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                assert_ne!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("sh"),
                    "shell script forbidden by Section 0: {}",
                    p.display()
                );
            }
        }
    }
}

const VALID_RENDERED: &str = r#"
apiVersion: v1
kind: ServiceAccount
metadata:
  name: rel-forge-hello
automountServiceAccountToken: false
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: rel-forge-hello-service-contract
  annotations:
    forge.mission-control/contract-version: "forge-hello-service/v1"
  labels:
    forge.mission-control/contract: service
data:
  contract.yaml: |
    schema_version: "forge-hello-service/v1"
    health:
      enabled: true
      liveness_path: "/healthz"
      readiness_path: "/readyz"
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: rel-forge-hello
spec:
  template:
    spec:
      automountServiceAccountToken: false
      securityContext:
        runAsNonRoot: true
        seccompProfile:
          type: RuntimeDefault
      containers:
        - name: forge-hello-service
          image: "ghcr.io/homelab-forge/forge-hello-service@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            runAsNonRoot: true
          livenessProbe:
            httpGet:
              path: /healthz
          readinessProbe:
            httpGet:
              path: /readyz
          resources:
            requests:
              cpu: 25m
            limits:
              cpu: 200m
---
apiVersion: v1
kind: Service
metadata:
  name: rel-forge-hello
spec:
  type: ClusterIP
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: rel-forge-hello
spec:
  podSelector: {}
"#;

#[test]
fn contract_task_passes_compliant_render_and_rejects_broken_manifests_red() {
    let cfg = K8sConfig::default();
    let mem = MemoryProcessClient::new();
    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::from_io(mem.clone()));
    let helm = CliHelmClient::new(cfg.helm.clone(), proc_ops);
    let task = HelmContractCheckTask::new(cfg.helm.clone(), helm);

    // Compliant manifest -> PASS
    mem.push_exit(0, b"lint ok", b"");
    mem.push_exit(0, VALID_RENDERED, b"");
    let ok = task
        .run(HelmContractCheckInput::for_chart(
            "rel",
            "forge-hello",
            "mission-control",
        ))
        .unwrap();
    assert!(ok.has_network_policy);
    assert_eq!(ok.document_count, 5);

    // Broken 1: :latest mutable tag -> RED
    let err = validate_rendered_manifest(
        &VALID_RENDERED.replace(
            "@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            ":latest",
        ),
        true,
        true,
    )
    .unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains(":latest")))
    );

    // Broken 2: automountServiceAccountToken: true -> RED
    let err = validate_rendered_manifest(
        &VALID_RENDERED.replace(
            "automountServiceAccountToken: false",
            "automountServiceAccountToken: true",
        ),
        true,
        true,
    )
    .unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains("automountServiceAccountToken")))
    );

    // Broken 3: missing /readyz probe -> RED
    let err = validate_rendered_manifest(
        &VALID_RENDERED.replace("path: /readyz", "path: /wrong"),
        true,
        true,
    )
    .unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains("/readyz")))
    );

    // Broken 4: missing service-contract label -> RED
    let err = validate_rendered_manifest(
        &VALID_RENDERED.replace(
            "forge.mission-control/contract: service",
            "forge.mission-control/contract: other",
        ),
        true,
        true,
    )
    .unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains("ConfigMap")))
    );
}

#[test]
fn canonical_chart_root_passes_validation_and_parent_dir_fails_closed() {
    let chart_root = repo_root().join("deploy/k8s/charts");
    let resolved = forge_k8s::validation::validate_chart_path(
        &chart_root,
        std::path::Path::new("forge-hello"),
    )
    .expect("canonicalized chart_root must pass validate_chart_path");
    assert!(
        resolved.join("Chart.yaml").is_file(),
        "resolved chart path {} must contain Chart.yaml",
        resolved.display()
    );

    let uncanonicalized_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("deploy/k8s/charts");
    let err = forge_k8s::validation::validate_chart_path(
        &uncanonicalized_root,
        std::path::Path::new("forge-hello"),
    )
    .unwrap_err();
    assert!(matches!(err, K8sError::Validation(msg) if msg.contains("`..`")));
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn tier3_live_helm_cli_contract_check() {
    let mut cfg = K8sConfig::default();
    cfg.helm.chart_root = repo_root().join("deploy/k8s/charts");
    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::from_io(
        SystemProcessClient::new(ProcessConfig::default()),
    ));
    let helm = CliHelmClient::new(cfg.helm.clone(), proc_ops);
    let report = HelmContractCheckTask::new(cfg.helm, helm)
        .run(HelmContractCheckInput::for_chart(
            "verify-forge-hello",
            "forge-hello",
            "mission-control",
        ))
        .expect("real helm lint + template + contract verification must pass");
    assert_eq!(report.document_count, 5);
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn agent_proxy_smoke_renders_separate_claims_and_credential_sources() {
    let k8s_root = repo_root().join("deploy/k8s");
    let mut config = K8sConfig::default().helm;
    config.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let task = HelmTemplateTask::new(config.clone(), CliHelmClient::new(config, process));
    let values_dir = k8s_root.join("environments/mission-control");
    for (agent, credentials) in [
        ("codex", &[][..]),
        ("grok", &["/home/lrocha/.grok/auth.json"][..]),
        (
            "agy",
            &[
                "/home/lrocha/.gemini/antigravity-cli/antigravity-oauth-token",
                "/home/lrocha/.config/antigravity/credential-user-scope",
            ][..],
        ),
        ("muse", &["/home/lrocha/.config/muse/auth.json"][..]),
    ] {
        let release = format!("forge-{agent}-proxy-smoke");
        let input = HelmTemplateInput {
            release: release.clone(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![values_dir.join(format!("{release}.yaml"))],
            set_values: Default::default(),
            set_string_values: Default::default(),
        };
        let report = task
            .run(input.clone())
            .expect("render agent smoke workload");
        let documents = parse_rendered_documents(&report.manifest_yaml).unwrap();
        assert_eq!(documents.len(), 4);
        let document = |kind: &str| documents.iter().find(|doc| doc["kind"] == kind).unwrap();
        let claim = &document("PersistentVolumeClaim")["metadata"];
        assert_eq!(
            claim["name"].as_str().unwrap(),
            format!("{release}-workspace")
        );
        assert_eq!(claim["annotations"]["helm.sh/resource-policy"], "keep");

        let deployment = &document("Deployment")["spec"];
        assert_eq!(deployment["strategy"]["type"], "Recreate");
        let pod = &deployment["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"].as_bool(), Some(false));
        let volumes = pod["volumes"].as_sequence().unwrap();
        assert!(volumes
            .iter()
            .any(|volume| { volume["persistentVolumeClaim"]["claimName"] == claim["name"] }));
        let sources: Vec<_> = volumes
            .iter()
            .filter(|volume| volume["name"].as_str().unwrap().starts_with("credential-"))
            .map(|volume| volume["hostPath"]["path"].as_str().unwrap())
            .collect();
        assert_eq!(sources, credentials);
        let policy = &document("NetworkPolicy")["spec"];
        assert!(policy["ingress"].as_sequence().unwrap().is_empty());
        assert!(policy["egress"].as_sequence().unwrap().is_empty());
        assert_eq!(
            document("ConfigMap")["data"]["checkout-head"]
                .as_str()
                .unwrap(),
            format!("ref: refs/heads/feature/{agent}\n")
        );
        let stages = pod["initContainers"].as_sequence().unwrap();
        let stage = |name: &str| stages.iter().position(|item| item["name"] == name).unwrap();
        assert!(stage("verify-assigned-branch") < stage("checkout-branch"));
        if agent == "codex" {
            // The Codex proxy tracks its branch tip like every other agent:
            // no pinned source revision annotation and no pin-only stages.
            assert!(deployment["template"]["metadata"]["annotations"]
                .get("forge.thedevex.com/source-revision")
                .is_none());
            let stages = pod["initContainers"].as_sequence().unwrap();
            let names: Vec<_> = stages
                .iter()
                .map(|item| item["name"].as_str().unwrap())
                .collect();
            for pin_stage in [
                "fetch-codex-source",
                "verify-codex-source",
                "verify-published-base",
                "verify-checkout-source",
                "verify-exact-checkout",
            ] {
                assert!(
                    !names.contains(&pin_stage),
                    "codex proxy must not render pin stage {pin_stage}"
                );
            }
            let checkout = stages
                .iter()
                .find(|item| item["name"] == "checkout-branch")
                .unwrap();
            let command = checkout["command"].as_sequence().unwrap();
            assert!(command
                .iter()
                .any(|arg| arg == "refs/remotes/origin/feature/codex"));
        }

        if agent == "grok" {
            let init = pod["initContainers"].as_sequence().unwrap();
            let stage = |name: &str| init.iter().position(|item| item["name"] == name).unwrap();
            let seed = stage("install-credential-0");
            assert!(stage("prepare-grok-auth") < seed);
            let seed_command = init[seed]["command"].as_sequence().unwrap();
            assert!(seed_command.iter().any(|arg| arg == "--no-clobber"));

            let override_report = task
                .run(HelmTemplateInput {
                    set_values: [("agentProxy.syncMain".into(), "false".into())].into(),
                    set_string_values: [
                        ("agentProxy.codex.mode".into(), "source-tree".into()),
                        ("agentProxy.codex.commit".into(), "b".repeat(40)),
                        (
                            "agentProxy.codex.reconciliationCommit".into(),
                            "c".repeat(40),
                        ),
                    ]
                    .into(),
                    ..input.clone()
                })
                .expect("render a reviewed source-tree override");
            let docs = parse_rendered_documents(&override_report.manifest_yaml).unwrap();
            let deployment = docs.iter().find(|doc| doc["kind"] == "Deployment").unwrap();
            let stages = deployment["spec"]["template"]["spec"]["initContainers"]
                .as_sequence()
                .unwrap();
            let stage = |name: &str| stages.iter().position(|item| item["name"] == name).unwrap();
            let adopt = stage("adopt-codex-tree");
            for check in [
                "clean-worktree",
                "clean-index",
                "verify-agent-ancestry",
                "verify-codex-ancestry",
                "verify-codex-tree",
            ] {
                assert!(
                    stage(check) < adopt,
                    "{check} must precede the fast-forward"
                );
            }
            let command = stages[adopt]["command"].as_sequence().unwrap();
            assert!(command.iter().any(|arg| arg == "--ff-only"));
        }

        if agent != "codex" {
            let fetch = stage("fetch-main");
            assert!(stages[fetch]["command"]
                .as_sequence()
                .unwrap()
                .iter()
                .any(|arg| arg == "refs/remotes/origin/main:refs/remotes/origin/main"));
            assert!(fetch < stage("checkout-branch"));
            for check in ["clean-worktree", "clean-index", "preview-main-merge"] {
                assert!(stage(check) < stage("merge-main"));
            }
            assert!(stage("merge-main") < stage("verify-main-ancestor"));
            assert!(stages.iter().all(|item| item["name"] != "fetch-codex"));

            let conflicting_sources = HelmTemplateInput {
                set_string_values: [
                    ("agentProxy.codex.mode".into(), "fetch".into()),
                    ("agentProxy.codex.commit".into(), "b".repeat(40)),
                ]
                .into(),
                ..input.clone()
            };
            let error = task.run(conflicting_sources).unwrap_err();
            assert!(error
                .to_string()
                .contains("without a Codex source override"));
        }

        let other_agent = if agent == "grok" { "agy" } else { "grok" };
        let error = task
            .run(HelmTemplateInput {
                release: format!("forge-{other_agent}-proxy-smoke"),
                ..input
            })
            .unwrap_err();
        assert!(matches!(
            error,
            K8sError::CommandFailed { stderr, .. }
                if stderr.contains("dedicated cicd smoke release")
        ));
    }
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn ci_runtime_smoke_isolates_the_pinned_binary_and_fixture_token() {
    let mut config = K8sConfig::default().helm;
    config.chart_root = repo_root().join("deploy/k8s/charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let task = HelmTemplateTask::new(config.clone(), CliHelmClient::new(config, process));
    let input = HelmTemplateInput {
        release: "forge-ci-smoke-aaaaaaaa".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-runtime-smoke".into(),
        values_files: Vec::new(),
        set_values: Default::default(),
        set_string_values: [
            ("role".into(), "ci".into()),
            ("sourceCommit".into(), "a".repeat(40)),
            ("sha256".into(), "b".repeat(64)),
            (
                "artifact".into(),
                "/mnt/data/homelab-build/test-main/output/target/release/forge-ci-service".into(),
            ),
            (
                "image".into(),
                format!("localhost/forge-base@sha256:{}", "c".repeat(64)),
            ),
        ]
        .into(),
    };
    let report = task.run(input.clone()).unwrap();
    let fixture = task
        .run(HelmTemplateInput {
            namespace: "forge-ci-smoke-aaaaaaaa-11111111-fixture".into(),
            ..input.clone()
        })
        .expect("render the protected action fixture");
    assert_eq!(fixture.document_count, report.document_count);
    assert!(task
        .run(HelmTemplateInput {
            namespace: "forge-ci-smoke-bbbbbbbb-11111111-fixture".into(),
            ..input.clone()
        })
        .is_err());
    let mut rebuild = input.clone();
    rebuild.namespace = "forge-ci-smoke-aaaaaaaa-11111111-fixture".into();
    rebuild.set_string_values.extend([
        ("role".into(), "ci-build".into()),
        ("bundle".into(), "/mnt/data/forge-homelab/external-delivery/submissions/11111111-2222-4333-8444-555555555555/candidate.bundle".into()),
        ("bundleSha256".into(), "d".repeat(64)),
        ("registry".into(), "/mnt/data/homelab-build/fixture/cargo-registry.tar".into()),
        ("registrySha256".into(), "e".repeat(64)),
    ]);
    let built = parse_rendered_documents(&task.run(rebuild).unwrap().manifest_yaml).unwrap();
    let job = built.iter().find(|doc| doc["kind"] == "Job").unwrap();
    let spec = &job["spec"]["template"]["spec"];
    assert_eq!(spec["automountServiceAccountToken"].as_bool(), Some(false));
    assert_eq!(spec["initContainers"][2]["name"], "verify-inputs");
    assert_eq!(spec["initContainers"][4]["name"], "fetch-source");
    assert!(spec["volumes"]
        .as_sequence()
        .unwrap()
        .iter()
        .any(|volume| volume["name"] == "output" && volume["emptyDir"].as_mapping().is_some()));
    let documents = parse_rendered_documents(&report.manifest_yaml).unwrap();
    let job = documents.iter().find(|doc| doc["kind"] == "Job").unwrap();
    let spec = &job["spec"]["template"]["spec"];
    assert_eq!(spec["automountServiceAccountToken"].as_bool(), Some(false));
    assert_eq!(spec["initContainers"][1]["name"], "verify-binary");
    assert_eq!(spec["initContainers"][2]["restartPolicy"], "Always");
    assert_eq!(spec["initContainers"][3]["name"], "without-token");
    assert_eq!(spec["containers"][0]["name"], "plan");
    assert!(spec["containers"][0]["env"][0]["value"].is_null());
    let policy = documents
        .iter()
        .find(|doc| doc["kind"] == "NetworkPolicy")
        .unwrap();
    assert_eq!(policy["spec"]["egress"].as_sequence().unwrap().len(), 0);
    assert_eq!(policy["spec"]["ingress"].as_sequence().unwrap().len(), 0);

    let mut unpinned = input;
    unpinned.set_string_values.remove("sha256");
    assert!(task.run(unpinned).is_err());
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn codex_workspace_coverage_mounts_only_its_selected_checkout() {
    let k8s_root = repo_root().join("deploy/k8s");
    let mut config = K8sConfig::default().helm;
    config.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let task = HelmTemplateTask::new(config.clone(), CliHelmClient::new(config, process));
    let input = HelmTemplateInput {
        release: "forge-codex-coverage-baseline-01".into(),
        namespace: "cicd".into(),
        chart_dir: "forge-agent-coverage".into(),
        values_files: vec![k8s_root.join("environments/mission-control/forge-codex-coverage.yaml")],
        set_values: Default::default(),
        set_string_values: [("sourceRevision".into(), "a".repeat(40))].into(),
    };
    let report = task.run(input.clone()).unwrap();
    let documents = parse_rendered_documents(&report.manifest_yaml).unwrap();
    let job = documents.iter().find(|doc| doc["kind"] == "Job").unwrap();
    let pod = &job["spec"]["template"]["spec"];
    assert_eq!(pod["shareProcessNamespace"].as_bool(), Some(true));
    let volume = pod["volumes"]
        .as_sequence()
        .unwrap()
        .iter()
        .find(|volume| volume["name"] == "workspace")
        .unwrap();
    assert_eq!(
        volume["persistentVolumeClaim"]["claimName"],
        "forge-codex-proxy-smoke-workspace"
    );
    let steps = pod["initContainers"].as_sequence().unwrap();
    let step = |name: &str| steps.iter().find(|entry| entry["name"] == name).unwrap();
    let coverage = step("coverage");
    let args = coverage["command"].as_sequence().unwrap();
    assert!(args.iter().any(|arg| arg == "--workspace"));
    assert!(args.iter().any(|arg| arg == "--no-fail-fast"));
    assert!(args.iter().any(|arg| arg == "--offline"));
    assert!(args.iter().any(|arg| arg == "--locked"));
    assert!(coverage["env"].as_sequence().unwrap().iter().any(|var| {
        var["name"] == "FORGE_PUBLIC_CONSUMER_TARGET_DIR"
            && var["value"] == "/workspace/coverage/public-consumer"
    }));
    assert!(coverage["volumeMounts"]
        .as_sequence()
        .unwrap()
        .iter()
        .any(|mount| mount["subPath"] == "homelab" && mount["readOnly"] == true));
    assert!(step("summary")["command"]
        .as_sequence()
        .unwrap()
        .iter()
        .any(|arg| arg == "--summary-only"));
    assert_eq!(pod["automountServiceAccountToken"].as_bool(), Some(false));
    assert!(task
        .run(HelmTemplateInput {
            set_string_values: BTreeMap::new(),
            ..input
        })
        .is_err());
}
