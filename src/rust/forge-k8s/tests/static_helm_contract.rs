//! Tier 3 static Helm contract checks: validates the checked-in `forge-hello` chart files
//! and proves deliberately broken manifests fail `HelmContractCheckTask` RED.

use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::boot::Config as ProcessConfig;
use forge_clients::process::{ProcessOps, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::port::CliHelmClient;
use forge_k8s::verify::contract::{
    validate_rendered_manifest, HelmContractCheckInput, HelmContractCheckTask,
};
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
