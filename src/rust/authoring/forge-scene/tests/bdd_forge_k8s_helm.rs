//! Layer 3 voice-checked BDD scenarios for `forge-k8s`.

use forge_clients::boot::{FsCoreMode, ProcessCoreMode};
use forge_clients::fs::{FsOps, FsService, MemoryFsClient};
use forge_clients::process::boot::memory::MemoryProcessClient;
use forge_clients::process::{ProcessOps, ProcessService};
use forge_clients::{register as register_clients, FacadeConfig};
use forge_core::bootstrap::{Registry, ValidationError};
use forge_core::bridge::DispatchError;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_core::task::Task;
use forge_k8s::assembly::register as register_k8s;
use forge_k8s::bridge::{
    build_bridge, K8sBridgeContext, K8sBridgeState, K8sCallerContext, K8sPayload, CONTRACT_VERSION,
    ROUTE_HELM_STATUS, ROUTE_K3S_NAMESPACES,
};
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::helm::tasks::{HelmStatusInput, HelmUpgradeInstallInput, HelmUpgradeInstallTask};
use forge_k8s::k3s::tasks::K3sNamespacesInput;
use forge_k8s::port::{CliHelmClient, CliK3sClient, MemoryHttpProbeClient};
use forge_k8s::recorded::RecordedLiveSmokeCluster;
use forge_k8s::verify::smoke::{LiveK3sSmokeInput, LiveK3sSmokeReport, LiveK3sSmokeTask};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

const FEATURE: &str = include_str!("../features/forge_k8s_helm.feature");

const SAMPLE_CHART_RENDER: &str = r#"
apiVersion: v1
kind: ServiceAccount
metadata:
  name: smoke-forge-hello
automountServiceAccountToken: false
---
apiVersion: v1
kind: ConfigMap
metadata:
  name: smoke-forge-hello-service-contract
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
  name: smoke-forge-hello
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
          image: "ghcr.io/homelab-forge/forge-hello-service@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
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
  name: smoke-forge-hello
spec:
  type: ClusterIP
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: smoke-forge-hello
spec:
  podSelector: {}
"#;

#[derive(Default)]
struct K8sWorld {
    config: K8sConfig,
    missing_proc_err: Option<ValidationError>,
    k3s_singleton_ready: bool,
    helm_singleton_ready: bool,
    mem_proc: MemoryProcessClient,
    denied_disallowed_ns: bool,
    denied_mutation: bool,
    preflight_err: bool,
    smoke_cleanup_failed_err: bool,
    recorded_cluster: RecordedLiveSmokeCluster,
    recorded_report: Option<LiveK3sSmokeReport>,
}

fn steps() -> Steps<K8sWorld> {
    Steps::new()
        .given(
            "composition can stage cluster and Helm configuration without side effects",
            |w: &mut K8sWorld, _| {
                w.config = K8sConfig::default();
                Ok(())
            },
        )
        .when(
            "bootstrap validates the registry with and without process provisioning",
            |w, _| {
                let without = Registry::new()
                    .register(register_k8s(w.config.clone()).map_err(|e| e.to_string())?)
                    .map_err(|r| r.reason().to_string())?;
                w.missing_proc_err = Some(without.freeze().unwrap_err().reason().clone());

                let clients_cfg = FacadeConfig::default()
                    .with_process(ProcessCoreMode::memory(w.mem_proc.clone()))
                    .with_fs(FsCoreMode::Memory(MemoryFsClient::new()));
                let clients_group = register_clients(clients_cfg).map_err(|e| e.to_string())?;
                let k8s_group = register_k8s(w.config.clone()).map_err(|e| e.to_string())?;
                let frozen = Registry::new()
                    .register(clients_group)
                    .map_err(|r| r.reason().to_string())?
                    .register(k8s_group)
                    .map_err(|r| r.reason().to_string())?
                    .freeze()
                    .map_err(|f| f.reason().to_string())?;
                let (((), facade_factory), k8s_factories) = frozen.into_factories();
                let facade = facade_factory.create().map_err(|e| e.to_string())?;
                let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::new(Arc::clone(
                    facade.process().map_err(|e| e.to_string())?.raw(),
                )));
                let k3s = Singleton::new(
                    k8s_factories
                        .k3s
                        .bind(Arc::clone(&proc_ops))
                        .create()
                        .map_err(|e| e.to_string())?,
                );
                let helm = Singleton::new(
                    k8s_factories
                        .helm
                        .bind(proc_ops)
                        .create()
                        .map_err(|e| e.to_string())?,
                );
                w.k3s_singleton_ready = k3s.acquire().is_ok();
                w.helm_singleton_ready = helm.acquire().is_ok();
                Ok(())
            },
        )
        .then(
            "missing process provisioning fails freeze validation immediately",
            |w, _| {
                ensure(
                    matches!(
                        w.missing_proc_err,
                        Some(ValidationError::MissingRequirement { .. })
                    ),
                    "missing process requirement must fail freeze",
                )
            },
        )
        .then(
            "full registration exposes singleton k3s and Helm clients",
            |w, _| {
                ensure(
                    w.k3s_singleton_ready && w.helm_singleton_ready,
                    "singleton k3s and Helm clients must be acquired",
                )
            },
        )
        .given(
            "a frozen dispatch bridge may enforce caller namespace and mutation rules",
            |w, _| {
                w.config = K8sConfig::default();
                w.mem_proc = MemoryProcessClient::new();
                Ok(())
            },
        )
        .when(
            "callers request status in a forbidden namespace or mutation without authority",
            |w, _| {
                let bridge = build_bridge(&w.config).map_err(|e| e.to_string())?;
                let proc_ops: Arc<dyn ProcessOps> =
                    Arc::new(ProcessService::from_io(w.mem_proc.clone()));
                let fs_ops: Arc<dyn FsOps> =
                    Arc::new(FsService::from_io(MemoryFsClient::new()));
                let state = K8sBridgeState::new(
                    w.config.clone(),
                    CliK3sClient::new(w.config.k3s.clone(), Arc::clone(&proc_ops)),
                    CliHelmClient::new(w.config.helm.clone(), proc_ops),
                    MemoryHttpProbeClient::new(),
                    fs_ops,
                );

                let ctx_ns = K8sBridgeContext {
                    caller: K8sCallerContext::mutating_namespace("kube-system"),
                    state: state.clone(),
                };
                let env_ns = Envelope::new(
                    Header::new(
                        RouteKey::new(ROUTE_HELM_STATUS, CONTRACT_VERSION).unwrap(),
                        "bdd-ns",
                    )
                    .unwrap(),
                    K8sPayload::HelmStatus(HelmStatusInput {
                        release: "forge-hello".into(),
                        namespace: "kube-system".into(),
                    }),
                );
                w.denied_disallowed_ns = matches!(
                    bridge.dispatch(env_ns, &ctx_ns),
                    Err(DispatchError::Admission(_))
                );

                let ctx_ro = K8sBridgeContext {
                    caller: K8sCallerContext::read_only(),
                    state,
                };
                let env_mut = Envelope::new(
                    Header::new(
                        RouteKey::new(ROUTE_K3S_NAMESPACES, CONTRACT_VERSION).unwrap(),
                        "bdd-mut",
                    )
                    .unwrap(),
                    K8sPayload::K3sNamespaces(K3sNamespacesInput::default()),
                );
                w.denied_mutation = matches!(
                    bridge.dispatch(env_mut, &ctx_ro),
                    Err(DispatchError::Admission(_))
                );
                Ok(())
            },
        )
        .then(
            "admission rejects both requests before executing any command",
            |w, _| {
                ensure(
                    w.denied_disallowed_ns
                        && w.denied_mutation
                        && w.mem_proc.recorded_requests().is_empty(),
                    "admission rejections must perform zero CLI calls",
                )
            },
        )
        .given(
            "Helm upgrade operations can enforce a dry-run preflight check",
            |w, _| {
                w.config = K8sConfig::default();
                w.mem_proc = MemoryProcessClient::new();
                w.mem_proc.push_exit(1, b"", b"preflight template error");
                Ok(())
            },
        )
        .when(
            "a preflight render fails during a live upgrade request",
            |w, _| {
                let proc_ops: Arc<dyn ProcessOps> =
                    Arc::new(ProcessService::from_io(w.mem_proc.clone()));
                let helm = CliHelmClient::new(w.config.helm.clone(), proc_ops);
                let res = HelmUpgradeInstallTask::new(w.config.helm.clone(), helm).run(
                    HelmUpgradeInstallInput {
                        release: "forge-hello".into(),
                        chart_dir: PathBuf::from("forge-hello"),
                        namespace: "mission-control".into(),
                        values_files: Vec::new(),
                        set_values: BTreeMap::new(),
                        set_string_values: BTreeMap::new(),
                        dry_run: false,
                        atomic: true,
                        wait: true,
                        timeout_secs: 60,
                        create_namespace: false,
                    },
                );
                w.preflight_err = matches!(res, Err(K8sError::CommandFailed { .. }));
                Ok(())
            },
        )
        .then(
            "the workflow stops with a command failure without mutating the cluster",
            |w, _| {
                let reqs = w.mem_proc.recorded_requests();
                ensure(
                    w.preflight_err
                        && reqs.len() == 1
                        && reqs[0].argv.iter().any(|arg| arg == "--dry-run=server"),
                    "only dry-run preflight should have run",
                )
            },
        )
        .given(
            "live smoke workflows need explicit opt-in, contract validation, and cleanup",
            |w, _| {
                w.config = K8sConfig::default();
                w.mem_proc = MemoryProcessClient::new();
                w.mem_proc.push_exit(0, b"lint ok", b"");
                w.mem_proc.push_exit(0, SAMPLE_CHART_RENDER, b"");
                w.mem_proc.push_exit(
                    0,
                    r#"{"items":[{"metadata":{"name":"mission-control"},"status":{"conditions":[{"type":"Ready","status":"True"}]}}]}"#,
                    b"",
                );
                w.mem_proc.push_exit(0, b"created", b"");
                w.mem_proc.push_exit(0, b"dry-run ok", b"");
                // CliHelmClient inspects rendered manifests for Recreate prepatch before live apply
                w.mem_proc.push_exit(0, br#"{"manifest":""}"#, b"");
                w.mem_proc.push_exit(0, b"deployed", b"");
                w.mem_proc.push_exit(0, b"condition met", b"");
                // cleanup after /healthz probe failure fails namespace deletion -> CleanupFailed
                w.mem_proc.push_exit(0, b"uninstalled", b"");
                w.mem_proc.push_exit(1, b"", b"delete namespace timed out");
                Ok(())
            },
        )
        .when(
            "an opted-in smoke run checks health probes and encounters a late failure",
            |w, _| {
                let proc_ops: Arc<dyn ProcessOps> =
                    Arc::new(ProcessService::from_io(w.mem_proc.clone()));
                let fs_ops: Arc<dyn forge_clients::fs::FsOps> =
                    Arc::new(FsService::from_io(MemoryFsClient::new()));
                let http = MemoryHttpProbeClient::new();
                http.push_ok(503, r#"{"status":"not_ready"}"#);
                let task = LiveK3sSmokeTask::new(
                    w.config.helm.clone(),
                    CliK3sClient::new(w.config.k3s.clone(), Arc::clone(&proc_ops)),
                    CliHelmClient::new(w.config.helm.clone(), proc_ops),
                    http,
                    fs_ops,
                );
                let res = task.run(LiveK3sSmokeInput {
                    opt_in_live_cluster: true,
                    release: "smoke".into(),
                    namespace: "forge-hello-smoke-bdd".into(),
                    chart_dir: PathBuf::from("forge-hello"),
                    values_files: Vec::new(),
                    set_values: BTreeMap::new(),
                    set_string_values: BTreeMap::new(),
                    probe_host: "127.0.0.1".into(),
                    probe_port: 8080,
                    probe_timeout_ms: 1000,
                    wait_timeout_secs: 60,
                    require_network_policy: true,
                    keep_namespace: false,
                    receipt_output_path: None,
                });
                w.smoke_cleanup_failed_err = matches!(res, Err(K8sError::CleanupFailed(_)));
                Ok(())
            },
        )
        .then(
            "Helm uninstall and namespace deletion still execute and fail closed if cleanup fails",
            |w, _| {
                let reqs = w.mem_proc.recorded_requests();
                ensure(
                    w.smoke_cleanup_failed_err
                        && reqs.len() == 10
                        && reqs[5].argv.ends_with(&["--output".into(), "json".into()])
                        && reqs[8].argv.first().map(String::as_str) == Some("helm")
                        && reqs[8].argv.iter().any(|arg| arg == "uninstall")
                        && reqs[9].argv.first().map(String::as_str) == Some("kubectl")
                        && reqs[9]
                            .argv
                            .windows(2)
                            .any(|pair| pair == ["delete", "namespace"]),
                    "uninstall and delete namespace must both execute and fail closed",
                )
            },
        )
        .given(
            "a recorded cluster fixture can emulate Mission Control without external tooling",
            |w, _| {
                let raw_repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../..");
                let repo = std::fs::canonicalize(&raw_repo)
                    .map_err(|e| format!("canonicalize repo root: {e}"))?;
                w.config = K8sConfig::default();
                w.config.helm.chart_root = repo.join("src/resources/deploy/k8s/charts");
                w.recorded_cluster = RecordedLiveSmokeCluster::new();
                w.recorded_report = None;
                Ok(())
            },
        )
        .when(
            "the smoke workflow deploys the chart and verifies live service endpoints",
            |w, _| {
                let fs_ops: Arc<dyn forge_clients::fs::FsOps> =
                    Arc::new(FsService::from_io(MemoryFsClient::new()));
                let task = LiveK3sSmokeTask::new(
                    w.config.helm.clone(),
                    w.recorded_cluster.k3s(),
                    w.recorded_cluster.helm(),
                    w.recorded_cluster.http(),
                    fs_ops,
                );
                let report = task
                    .run(LiveK3sSmokeInput {
                        opt_in_live_cluster: true,
                        release: "bdd-recorded-hello".into(),
                        namespace: "forge-hello-smoke-bdd-recorded".into(),
                        chart_dir: PathBuf::from("forge-hello"),
                        values_files: Vec::new(),
                        set_values: BTreeMap::new(),
                        set_string_values: BTreeMap::new(),
                        probe_host: "127.0.0.1".into(),
                        probe_port: 18080,
                        probe_timeout_ms: 5_000,
                        wait_timeout_secs: 120,
                        require_network_policy: true,
                        keep_namespace: false,
                        receipt_output_path: None,
                    })
                    .map_err(|e| e.to_string())?;
                w.recorded_report = Some(report);
                Ok(())
            },
        )
        .then(
            "the report confirms healthy pods, service contracts, and clean teardown",
            |w, _| {
                let Some(report) = w.recorded_report.as_ref() else {
                    return ensure(false, "recorded smoke report must be present");
                };
                ensure(
                    report.cleanup_confirmed
                        && report.hello_service == "forge-hello-service"
                        && report.hello_status == "ok"
                        && report.health_report.health.status == "healthy"
                        && !report.health_report.pods.is_empty()
                        && report.health_report.pods.iter().all(|p| p.healthy)
                        && !report.health_report.service_contracts.is_empty()
                        && !w
                            .recorded_cluster
                            .namespaces()
                            .contains(&"forge-hello-smoke-bdd-recorded".to_string()),
                    "recorded smoke report must confirm healthy workloads and clean teardown",
                )
            },
        )
}

#[test]
fn forge_k8s_helm_feature() {
    verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_k8s_helm.feature failed:\n{errors}"));
}
