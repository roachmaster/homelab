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
    let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
    std::fs::canonicalize(&raw).expect("canonicalize repo root")
}

#[test]
fn checked_in_forge_hello_chart_satisfies_stateless_contract_and_has_no_shell_scripts() {
    let chart = repo_root().join("src/resources/deploy/k8s/charts/forge-hello");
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

    // No .sh files anywhere under src/resources/deploy/k8s.
    let mut stack = vec![repo_root().join("src/resources/deploy/k8s")];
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
          image: "ghcr.io/homelab-forge/forge-hello-service:v1"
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

    // The single local base image may use :latest. Every other :latest tag is RED.
    assert!(validate_rendered_manifest(
        &VALID_RENDERED.replace(
            "ghcr.io/homelab-forge/forge-hello-service:v1",
            "localhost/forge-base:latest",
        ),
        true,
    )
    .is_ok());

    // Broken 1: non-localhost :latest mutable tag -> RED
    let err =
        validate_rendered_manifest(&VALID_RENDERED.replace(":v1", ":latest"), true).unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains(":latest")))
    );

    // Application images may still be digest-pinned. A forge-base digest pin is RED.
    assert!(validate_rendered_manifest(
        &VALID_RENDERED.replace(
            "ghcr.io/homelab-forge/forge-hello-service:v1",
            &format!(
                "ghcr.io/homelab-forge/forge-hello-service@sha256:{}",
                "a".repeat(64)
            ),
        ),
        true,
    )
    .is_ok());
    let err = validate_rendered_manifest(
        &VALID_RENDERED.replace(
            "ghcr.io/homelab-forge/forge-hello-service:v1",
            &format!("localhost/forge-base:latest@sha256:{}", "b".repeat(64)),
        ),
        true,
    )
    .unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains("@sha256:")))
    );

    // Broken 2: automountServiceAccountToken: true -> RED
    let err = validate_rendered_manifest(
        &VALID_RENDERED.replace(
            "automountServiceAccountToken: false",
            "automountServiceAccountToken: true",
        ),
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
    )
    .unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains("ConfigMap")))
    );
}

#[test]
fn canonical_chart_root_passes_validation_and_parent_dir_fails_closed() {
    let chart_root = repo_root().join("src/resources/deploy/k8s/charts");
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
        .join("../../../..")
        .join("src/resources/deploy/k8s/charts");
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
    cfg.helm.chart_root = repo_root().join("src/resources/deploy/k8s/charts");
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
fn agent_proxy_stages_and_executes_its_own_immutable_bundle() {
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
    let mut config = K8sConfig::default().helm;
    config.chart_root = k8s_root.join("charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let task = HelmTemplateTask::new(config.clone(), CliHelmClient::new(config, process));
    let mut shared_image = None;
    for agent in ["codex", "grok", "agy", "muse"] {
        let release = format!("forge-{agent}-proxy-smoke");
        let input = HelmTemplateInput {
            release: release.clone(),
            namespace: "cicd".into(),
            chart_dir: "forge-runtime".into(),
            values_files: vec![
                k8s_root.join(format!("environments/mission-control/{release}.yaml"))
            ],
            set_values: Default::default(),
            set_string_values: Default::default(),
        };
        let report = task
            .run(input.clone())
            .unwrap_or_else(|error| panic!("Helm must render {release}: {error}"));
        let docs = parse_rendered_documents(&report.manifest_yaml).unwrap();
        // Muse is the sole owner of the shared distribution claims in cicd.
        let distribution_claims: &[(&str, &str)] = if agent == "muse" {
            &[
                ("forge-main-binaries", "main"),
                ("forge-release-binaries", "release"),
                ("forge-release-candidate-binaries", "releaseCandidate"),
            ]
        } else {
            &[]
        };
        assert_eq!(docs.len(), 5 + distribution_claims.len(), "{release}");
        let doc = |kind: &str| docs.iter().find(|doc| doc["kind"] == kind).unwrap();
        let pvc = |name: &str| {
            docs.iter()
                .find(|doc| {
                    doc["kind"] == "PersistentVolumeClaim" && doc["metadata"]["name"] == name
                })
                .unwrap_or_else(|| panic!("{release} must render PVC {name}"))
        };
        let claim = pvc(&format!("{release}-workspace"));
        assert_eq!(
            claim["metadata"]["annotations"]["helm.sh/resource-policy"],
            "keep"
        );
        assert_eq!(claim["spec"]["resources"]["requests"]["storage"], "64Gi");
        let control_git_claim = pvc(&format!("{release}-control-git"));
        assert_eq!(
            control_git_claim["metadata"]["annotations"]["helm.sh/resource-policy"],
            "keep"
        );
        assert_eq!(
            control_git_claim["spec"]["accessModes"],
            serde_yaml_ng::Value::Sequence(vec![serde_yaml_ng::Value::String(
                "ReadWriteOnce".into()
            )])
        );
        assert_eq!(
            control_git_claim["spec"]["storageClassName"],
            "forge-workspace-local"
        );
        assert_eq!(
            control_git_claim["spec"]["resources"]["requests"]["storage"],
            "2Gi"
        );
        for &(name, stage) in distribution_claims {
            let claim = pvc(name);
            assert_eq!(
                claim["metadata"]["labels"]["forge.dev/distribution-stage"],
                stage
            );
            assert_eq!(
                claim["metadata"]["annotations"]["helm.sh/resource-policy"],
                "keep"
            );
            assert_eq!(claim["spec"]["resources"]["requests"]["storage"], "8Gi");
        }
        let deployment = &doc("Deployment")["spec"];
        assert_eq!(deployment["strategy"]["type"], "Recreate");
        let pod = &deployment["template"]["spec"];
        assert_eq!(pod["automountServiceAccountToken"].as_bool(), Some(false));
        let init = &pod["initContainers"].as_sequence().unwrap();
        assert_eq!(init.len(), 2);
        assert_eq!(init[0]["name"], "stage-proxy-tools");
        assert_eq!(init[0]["command"][0], "/usr/bin/install");
        assert!(init[0]["volumeMounts"]
            .as_sequence()
            .unwrap()
            .iter()
            .all(|mount| mount["name"] != "workspace"));
        assert_eq!(init[1]["name"], "stage-verified-bundle");
        assert_eq!(
            init[1]["command"][0],
            "/run/forge-tools/forge-proxy-bootstrap"
        );
        let init_workspace: Vec<_> = init[1]["volumeMounts"]
            .as_sequence()
            .unwrap()
            .iter()
            .filter(|mount| mount["name"] == "workspace")
            .collect();
        assert_eq!(init_workspace.len(), 1);
        assert_eq!(init_workspace[0]["subPath"], "binaries");
        assert_eq!(init_workspace[0]["mountPath"], "/workspace/binaries");
        let run = pod["containers"]
            .as_sequence()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "smoke")
            .unwrap();
        assert_eq!(
            run["command"][0],
            "/run/forge-version/current/bin/forge-agent-proxy"
        );
        let image = run["image"].as_str().unwrap();
        assert!(
            forge_k8s::base_image::is_valid_forge_base_ref(image),
            "invalid shared Forge base image: {image}"
        );
        assert_eq!(image, shared_image.get_or_insert_with(|| image.to_owned()));
        assert_eq!(init[0]["image"].as_str(), Some(image));
        assert_eq!(init[1]["image"].as_str(), Some(image));
        for container in [&init[0], &init[1], run] {
            let env = container["env"].as_sequence().unwrap();
            let assignment = |name: &str| {
                env.iter().find(|e| e["name"] == name).unwrap()["value"]
                    .as_str()
                    .unwrap()
            };
            assert_eq!(assignment("FORGE_AGENT"), agent);
            assert_eq!(assignment("FORGE_AGENT_BRANCH"), format!("feature/{agent}"));
        }
        let volumes = pod["volumes"].as_sequence().unwrap();
        assert!(volumes.iter().all(|v| v.get("hostPath").is_none()
            || (v["name"] == "database-socket" && v["hostPath"]["path"] == "/run/postgresql")
            || (v["name"] == "verification-results"
                && v["hostPath"]["path"] == "/var/lib/forge-provisioning/delivery-ci-results")));
        assert!(volumes.iter().any(|v| v["name"] == "distribution"
            && v["persistentVolumeClaim"]["claimName"] == "forge-main-binaries"
            && v["persistentVolumeClaim"]["readOnly"].as_bool() == Some(true)));
        assert!(volumes.iter().any(|v| v["name"] == "control-git"
            && v.get("emptyDir").is_none()
            && v["persistentVolumeClaim"]["claimName"] == format!("{release}-control-git")
            && v["persistentVolumeClaim"]["readOnly"].as_bool() != Some(true)));
        assert!(run["volumeMounts"]
            .as_sequence()
            .unwrap()
            .iter()
            .all(|v| v["name"] != "distribution"
                && v["name"] != "control-git"
                && (v["name"] == "tmp" || v["readOnly"].as_bool() == Some(true))));
        assert!(run["volumeMounts"]
            .as_sequence()
            .unwrap()
            .iter()
            .any(|v| v["name"] == "workspace"
                && v["mountPath"] == "/workspace"
                && v["readOnly"].as_bool() == Some(true)));
        for init_container in [&init[0], &init[1]] {
            assert!(init_container["volumeMounts"]
                .as_sequence()
                .unwrap()
                .iter()
                .all(|mount| mount["name"] != "control-git"));
        }
        let policy = &doc("NetworkPolicy")["spec"];
        assert!(policy["ingress"].as_sequence().unwrap().is_empty());
        assert!(policy["egress"].as_sequence().unwrap().is_empty());
        let wake = docs
            .iter()
            .find(|d| {
                d["kind"] == "NetworkPolicy"
                    && d["metadata"]["name"] == format!("{release}-workspace-wake")
            })
            .unwrap();
        let egress = wake["spec"]["egress"].as_sequence().unwrap();
        assert_eq!(egress.len(), 3);
        assert_eq!(egress[2]["ports"].as_sequence().unwrap().len(), 1);
        assert_eq!(egress[2]["ports"][0]["port"].as_i64(), Some(443));
        assert_eq!(egress[2]["ports"][0]["protocol"], "TCP");
        let github_cidrs = egress[2]["to"].as_sequence().unwrap();
        assert_eq!(github_cidrs.len(), 2);
        assert_eq!(github_cidrs[0]["ipBlock"]["cidr"], "140.82.112.0/20");
        assert_eq!(github_cidrs[1]["ipBlock"]["cidr"], "192.30.252.0/22");
        assert_eq!(
            egress[0]["to"][0]["podSelector"]["matchLabels"]["app.kubernetes.io/name"],
            "forge-jetstream"
        );
        assert_eq!(egress[0]["ports"][0]["port"].as_i64(), Some(4222));
        assert_eq!(
            egress[1]["to"][0]["namespaceSelector"]["matchLabels"]["kubernetes.io/metadata.name"],
            "kube-system"
        );
        assert_eq!(
            egress[1]["to"][0]["podSelector"]["matchLabels"]["k8s-app"],
            "kube-dns"
        );
        assert!(egress[1]["ports"]
            .as_sequence()
            .unwrap()
            .iter()
            .all(|p| p["port"].as_i64() == Some(53)));
        assert!(volumes.iter().any(|v| v["name"] == "workspace-broker"
            && v["secret"]["secretName"] == format!("forge-jetstream-workspace-{agent}")
            && v["secret"]["optional"].as_bool() == Some(true)));
        assert!(run["volumeMounts"]
            .as_sequence()
            .unwrap()
            .iter()
            .all(|m| m["name"] != "workspace-broker"));
        let control = pod["containers"]
            .as_sequence()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "workspace-control")
            .unwrap();
        assert_eq!(control["securityContext"]["runAsUser"], 994);
        assert_eq!(
            control["command"][0],
            "/run/forge-tools/forge-workspace-control"
        );
        let mounts = control["volumeMounts"].as_sequence().unwrap();
        assert!(mounts.iter().any(|v| v["name"] == "workspace"
            && v["mountPath"] == "/workspace"
            && v["readOnly"] == true
            && v.get("subPath").is_none()
            && v.get("subPathExpr").is_none()));
        assert!(mounts.iter().any(|v| v["name"] == "control-git"
            && v["mountPath"] == "/var/lib/forge-control-git"
            && v["readOnly"].as_bool() != Some(true)
            && v.get("subPath").is_none()
            && v.get("subPathExpr").is_none()));
        assert!(control["env"]
            .as_sequence()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "FORGE_CONTROL_GIT_DIR"
                && e["value"] == "/var/lib/forge-control-git"));
        assert!(mounts.iter().any(|v| v["name"] == "github-token"
            && v["mountPath"] == "/run/forge-github"
            && v["readOnly"] == true));
        let github_token = &volumes
            .iter()
            .find(|v| v["name"] == "github-token")
            .unwrap()["secret"];
        assert_eq!(
            github_token["secretName"],
            format!("forge-{agent}-github-token")
        );
        assert_eq!(github_token["defaultMode"].as_i64(), Some(0o440));
        assert_eq!(github_token["items"].as_sequence().unwrap().len(), 1);
        assert_eq!(github_token["items"][0]["key"], "token");
        assert_eq!(github_token["items"][0]["path"], "token");
        for container in [&init[0], &init[1], run] {
            for mount in container["volumeMounts"].as_sequence().unwrap() {
                let volume = volumes.iter().find(|v| v["name"] == mount["name"]).unwrap();
                assert!(volume.get("secret").is_none() && volume.get("projected").is_none());
            }
            assert!(container.get("envFrom").is_none());
            assert!(container["env"]
                .as_sequence()
                .unwrap()
                .iter()
                .all(|var| var["valueFrom"].get("secretKeyRef").is_none()));
        }
        assert!(mounts
            .iter()
            .any(|v| v["name"] == "tools" && v["readOnly"] == true));
        assert!(mounts
            .iter()
            .any(|v| v["name"] == "database-socket" && v["readOnly"] == true));
        assert!(mounts.iter().any(|v| v["name"] == "verification-results"
            && v["mountPath"] == "/run/forge-verification-results"
            && v["readOnly"] == true));
        assert!(control["env"]
            .as_sequence()
            .unwrap()
            .iter()
            .any(|e| e["name"] == "FORGE_VERIFICATION_RESULTS_DIR"
                && e["value"] == "/run/forge-verification-results"));
        assert!(mounts.iter().all(|v| v["name"] != "distribution"));
        assert!(run["volumeMounts"]
            .as_sequence()
            .unwrap()
            .iter()
            .all(|v| v["name"] != "database-socket" && v["name"] != "verification-results"));
        for (key, value) in [
            ("branch", "main"),
            ("cliSource", "/tmp/foreign"),
            ("cliSha256", "bad"),
            ("commit", "old"),
        ] {
            let bad = HelmTemplateInput {
                set_string_values: [(format!("agentProxy.{key}"), value.into())].into(),
                ..input.clone()
            };
            assert!(task
                .run(bad)
                .unwrap_err()
                .to_string()
                .contains("assigned feature branch"));
        }
        let wrong = HelmTemplateInput {
            release: "foreign-release".into(),
            ..input
        };
        assert!(task
            .run(wrong)
            .unwrap_err()
            .to_string()
            .contains("dedicated cicd release"));
    }
}

#[test]
fn ci_runtime_smoke_isolates_the_pinned_binary_and_fixture_token() {
    let mut config = K8sConfig::default().helm;
    config.chart_root = repo_root().join("src/resources/deploy/k8s/charts");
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
            ("image".into(), "localhost/forge-base:latest".into()),
        ]
        .into(),
    };
    let report = task
        .run(input.clone())
        .expect("Helm must render the pinned CI smoke chart");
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
    assert_eq!(
        job["metadata"]["annotations"]["forge.thedevex.com/cargo-registry-sha256"].as_str(),
        Some("e".repeat(64).as_str())
    );
    assert_eq!(
        spec["containers"][0]["command"][1],
        "/sealed/candidate.bundle"
    );
    assert_eq!(
        spec["containers"][0]["command"][2],
        "/sealed/cargo-registry.tar"
    );
    assert_eq!(
        spec["containers"][1]["command"][1],
        "/out/target/release/forge-ci-service"
    );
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
    let init = spec["initContainers"].as_sequence().unwrap();
    let init_names: Vec<_> = init
        .iter()
        .map(|container| container["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        init_names,
        [
            "copy-binary",
            "verify-binary",
            "observed-binary-digest",
            "planner",
            "without-token"
        ]
    );
    let digest = &init[2];
    assert_eq!(digest["command"][0], "/usr/bin/sha256sum");
    assert_eq!(digest["command"][1], "/runtime/forge-ci-service");
    assert_eq!(init[3]["restartPolicy"], "Always");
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
    let k8s_root = repo_root().join("src/resources/deploy/k8s");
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
    assert!(args.iter().any(|arg| arg == "src/rust/ci/Cargo.toml"));
    assert!(args.iter().any(|arg| arg == "forge-ci-coverage"));
    assert!(args.iter().any(|arg| arg == "--offline"));
    assert!(args.iter().any(|arg| arg == "--locked"));
    assert_eq!(
        args.last().unwrap().as_str(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert!(coverage["volumeMounts"]
        .as_sequence()
        .unwrap()
        .iter()
        .any(|mount| mount["subPath"] == "homelab" && mount["readOnly"] == true));
    assert_eq!(
        pod["containers"][0]["command"][1],
        "/workspace/coverage/forge-codex-coverage-baseline-01/summary.json"
    );
    assert_eq!(pod["automountServiceAccountToken"].as_bool(), Some(false));
    assert!(task
        .run(HelmTemplateInput {
            set_string_values: BTreeMap::new(),
            ..input
        })
        .is_err());
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn coverage_job_checks_and_launches_the_same_private_copy() {
    let root = repo_root();
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = root.join("src/resources/deploy/k8s/charts");
    let proc = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let task = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, proc));
    let result = task
        .run(HelmTemplateInput {
            release: "forge-grok-coverage-implement-01".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-agent-coverage".into(),
            values_files: vec![
                root.join("src/resources/deploy/k8s/environments/mission-control/forge-grok-coverage.yaml"),
                root.join("src/rust/infrastructure/forge-k8s/tests/fixtures/grok-coverage-job.yaml"),
            ],
            set_string_values: Default::default(),
            set_values: Default::default(),
        })
        .unwrap();
    let docs = parse_rendered_documents(&result.manifest_yaml).unwrap();
    let config = docs.iter().find(|doc| doc["kind"] == "ConfigMap").unwrap();
    let job = docs.iter().find(|doc| doc["kind"] == "Job").unwrap();
    let spec = &job["spec"]["template"]["spec"];
    let init = spec["initContainers"].as_sequence().unwrap();
    let stage = init
        .iter()
        .position(|c| c["name"] == "stage-job-cli")
        .unwrap();
    assert!(init.iter().all(|c| c["name"] != "verify-cli"));
    let source = init[stage]["command"].as_sequence().unwrap();
    assert_eq!(source[source.len() - 2], "/agent-bin/active/bin/grok");
    assert_eq!(source.last().unwrap().as_str(), Some("/job-cli/grok"));
    assert!(config["data"]
        .as_mapping()
        .unwrap()
        .get("cli.sha256")
        .is_none());
    let main = &spec["containers"][0];
    assert_eq!(main["command"][0], "/job-cli/grok");
    for c in init.iter().skip(stage + 1).chain(std::iter::once(main)) {
        for m in c["volumeMounts"].as_sequence().unwrap() {
            if m["name"] == "job-cli" {
                assert_eq!(m["readOnly"], true);
                assert_eq!(m["mountPath"], "/job-cli");
            }
        }
    }
    for c in [main] {
        assert!(c["volumeMounts"]
            .as_sequence()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "job-cli"));
    }
    assert!(spec["volumes"]
        .as_sequence()
        .unwrap()
        .iter()
        .any(|v| v["name"] == "job-cli" && v["emptyDir"].is_mapping()));
}

#[test]
#[ignore = "requires helm binary installed on host"]
fn workspace_subscriber_credentials_are_scoped_to_the_declared_durable_consumers() {
    use sha2::{Digest, Sha256};
    let root = repo_root();
    let mut helm = K8sConfig::default().helm;
    helm.chart_root = root.join("src/resources/deploy/k8s/charts");
    let process = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    let task = HelmTemplateTask::new(helm.clone(), CliHelmClient::new(helm, process));
    let output = task
        .run(HelmTemplateInput {
            release: "forge-jetstream".into(),
            namespace: "cicd".into(),
            chart_dir: "forge-jetstream".into(),
            values_files: vec![root.join(
                "src/resources/deploy/k8s/environments/mission-control/forge-jetstream.yaml",
            )],
            set_string_values: Default::default(),
            set_values: Default::default(),
        })
        .unwrap();
    let docs = parse_rendered_documents(&output.manifest_yaml).unwrap();
    let config = docs.iter().find(|d| d["kind"] == "ConfigMap").unwrap()["data"]
        ["nats-server.conf"]
        .as_str()
        .unwrap();
    let template = &docs.iter().find(|d| d["kind"] == "StatefulSet").unwrap()["spec"]["template"];
    let digest = format!("{:x}", Sha256::digest(config.as_bytes()));
    assert_eq!(
        template["metadata"]["annotations"]["checksum/configuration"].as_str(),
        Some(digest.as_str())
    );
    let env = template["spec"]["containers"][0]["env"]
        .as_sequence()
        .unwrap();
    let agents: Vec<String> = serde_json::from_str(include_str!(
        "../../../../resources/deploy/k8s/charts/forge-jetstream/files/workspace-agents.json"
    ))
    .unwrap();
    for agent in agents {
        let principal = format!("workspace-{agent}");
        let name = format!("forge-jetstream-{principal}");
        assert!(docs
            .iter()
            .any(|d| d["kind"] == "Secret" && d["metadata"]["name"] == name));
        assert!(env
            .iter()
            .any(|var| var["valueFrom"]["secretKeyRef"]["name"] == name));
        let permissions = config
            .split_once(&format!("user: \"{principal}\""))
            .unwrap()
            .1
            .split_once('}')
            .unwrap()
            .0;
        let publish = permissions
            .lines()
            .find(|line| line.contains("publish:"))
            .unwrap()
            .trim();
        assert_eq!(publish, format!("publish: [\"$JS.API.STREAM.INFO.FORGE_WORKSPACES\", \"$JS.API.CONSUMER.INFO.FORGE_WORKSPACES.{agent}\", \"$JS.API.CONSUMER.MSG.NEXT.FORGE_WORKSPACES.{agent}\", \"$JS.ACK.FORGE_WORKSPACES.{agent}.>\", \"$JS.API.CONSUMER.INFO.FORGE_WORKSPACES.pvc-ready-{agent}\", \"$JS.API.CONSUMER.MSG.NEXT.FORGE_WORKSPACES.pvc-ready-{agent}\", \"$JS.ACK.FORGE_WORKSPACES.pvc-ready-{agent}.>\", \"forge.workspaces.pvc-ready.{agent}\", \"forge.workspaces.pr-ready.{agent}\"]"));
        let subscribe = permissions
            .lines()
            .find(|line| line.contains("subscribe:"))
            .unwrap()
            .trim();
        assert_eq!(
            subscribe,
            format!(
                "subscribe: [\"_INBOX.FORGE.WORKSPACE.{}.>\"]",
                agent.to_uppercase()
            )
        );
    }
}
