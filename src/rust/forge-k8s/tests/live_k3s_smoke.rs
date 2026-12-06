//! Tier 4 gated live k3s smoke verification (explicit opt-in, outside `make ci`).
//!
//! Invoke with:
//! `FORGE_K8S_LIVE_SMOKE=1 FORGE_HELLO_PROBE_HOST=<host> FORGE_HELLO_PROBE_PORT=<port> \
//!  cargo test --manifest-path src/rust/Cargo.toml --offline --locked -p forge-k8s --test live_k3s_smoke -- --ignored`

use forge_clients::fs::{FsConfig, FsOps, FsService, MemoryFsClient, SystemFsClient};
use forge_clients::process::boot::Config as ProcessConfig;
use forge_clients::process::{ProcessOps, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::port::{CliHelmClient, CliK3sClient, TcpHttpProbeClient};
use forge_k8s::recorded::RecordedLiveSmokeCluster;
use forge_k8s::verify::smoke::{LiveK3sSmokeInput, LiveK3sSmokeTask};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "fixtures/workspace_admission_smoke.rs"]
mod workspace_admission;

#[test]
#[ignore = "explicit opt-in live k3s cluster smoke (set FORGE_K8S_LIVE_SMOKE=1)"]
fn tier4_live_k3s_smoke_deploy_verify_and_cleanup() {
    let opt_in = std::env::var("FORGE_K8S_LIVE_SMOKE").as_deref() == Ok("1");
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let raw_repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..");
    let repo = std::fs::canonicalize(&raw_repo).expect("canonicalize repo root");
    let mut cfg = K8sConfig::default();
    cfg.helm.chart_root = repo.join("src/resources/deploy/k8s/charts");
    let protected_main = std::env::var("FORGE_REQUIRE_K3S_SMOKE").as_deref() == Ok("1");
    let mut overrides = BTreeMap::new();
    if protected_main {
        assert!(
            opt_in,
            "protected main requires the dedicated K3s smoke environment"
        );
        let path = std::fs::canonicalize(
            std::env::var_os("FORGE_SMOKE_KUBECONFIG").expect("protected smoke kubeconfig"),
        )
        .expect("readable smoke kubeconfig");
        let ctx = std::env::var("FORGE_SMOKE_CONTEXT").expect("isolated protected smoke context");
        assert!(!ctx.trim().is_empty());
        cfg.k3s.kubeconfig_path = Some(path.clone());
        cfg.helm.kubeconfig_path = Some(path);
        cfg.k3s.context_name = Some(ctx.clone());
        cfg.helm.kube_context = Some(ctx);
        let digest =
            std::env::var("FORGE_SMOKE_IMAGE_DIGEST").expect("qualified hello image digest");
        forge_k8s::validation::validate_pinned_image_digest(&format!("smoke@{digest}")).unwrap();
        assert_ne!(digest, format!("sha256:{}", "0".repeat(64)));
        overrides.insert("image.digest".into(), digest);
        overrides.insert(
            "release.id".into(),
            format!("smoke-{ts}-{}", std::process::id()),
        );
    }

    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::from_io(
        SystemProcessClient::new(ProcessConfig::default()),
    ));
    let fs_ops: Arc<dyn FsOps> =
        Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default())));

    let task = LiveK3sSmokeTask::new(
        cfg.helm.clone(),
        CliK3sClient::new(cfg.k3s.clone(), Arc::clone(&proc_ops)),
        CliHelmClient::new(cfg.helm, proc_ops),
        TcpHttpProbeClient::new(),
        fs_ops,
    );

    if protected_main {
        let digest = std::env::var("FORGE_SMOKE_WORKSPACE_IMAGE_DIGEST")
            .expect("protected candidate's qualified workspace supervisor digest");
        let transport = Arc::new(ProcessService::from_io(SystemProcessClient::new(
            ProcessConfig::default(),
        )));
        workspace_admission::qualify(&CliK3sClient::new(cfg.k3s.clone(), transport), &digest)
            .expect("candidate supervisor must confirm all four writer policies");
    }

    let host = if protected_main {
        std::env::var("FORGE_HELLO_PROBE_HOST")
            .expect("protected runner route to the fixture service")
    } else {
        std::env::var("FORGE_HELLO_PROBE_HOST").unwrap_or_else(|_| "127.0.0.1".into())
    };
    let port: u16 = std::env::var("FORGE_HELLO_PROBE_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8080);

    let res = task.run(LiveK3sSmokeInput {
        opt_in_live_cluster: opt_in,
        release: format!("hello-smoke-{ts}"),
        namespace: format!("forge-hello-smoke-{ts}"),
        chart_dir: PathBuf::from("forge-hello"),
        values_files: Vec::new(),
        set_values: BTreeMap::new(),
        set_string_values: overrides,
        probe_host: host,
        probe_port: port,
        probe_timeout_ms: 5_000,
        wait_timeout_secs: 120,
        require_pinned_digest: true,
        require_network_policy: true,
        keep_namespace: false,
        receipt_output_path: None,
    });

    if !opt_in {
        assert!(matches!(res, Err(K8sError::Admission(_))));
        return;
    }
    let report = res.expect("live k3s smoke must succeed and confirm cleanup");
    assert!(report.cleanup_confirmed);
    assert_eq!(report.hello_status, "ok");
    assert_eq!(report.health_report.health.status, "healthy");
}

fn canonical_chart_config() -> K8sConfig {
    let raw_repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..");
    let repo = std::fs::canonicalize(&raw_repo).expect("canonicalize repo root");
    let mut cfg = K8sConfig::default();
    cfg.helm.chart_root = repo.join("src/resources/deploy/k8s/charts");
    cfg
}

fn recorded_smoke_input(
    release: &str,
    namespace: &str,
    receipt: Option<PathBuf>,
) -> LiveK3sSmokeInput {
    LiveK3sSmokeInput {
        opt_in_live_cluster: true,
        release: release.to_string(),
        namespace: namespace.to_string(),
        chart_dir: PathBuf::from("forge-hello"),
        values_files: Vec::new(),
        set_values: BTreeMap::new(),
        set_string_values: BTreeMap::new(),
        probe_host: "127.0.0.1".to_string(),
        probe_port: 18080,
        probe_timeout_ms: 5_000,
        wait_timeout_secs: 120,
        require_pinned_digest: true,
        require_network_policy: true,
        keep_namespace: false,
        receipt_output_path: receipt,
    }
}

#[test]
fn tier4_recorded_in_memory_k3s_smoke_deploy_verify_and_cleanup() {
    let cfg = canonical_chart_config();
    let cluster = RecordedLiveSmokeCluster::new();
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));
    let receipt_path = PathBuf::from("/receipts/tier4-recorded-smoke.json");

    let task = LiveK3sSmokeTask::new(
        cfg.helm,
        cluster.k3s(),
        cluster.helm(),
        cluster.http(),
        Arc::clone(&fs_ops),
    );
    let report = task
        .run(recorded_smoke_input(
            "hello-smoke-recorded",
            "forge-hello-smoke-recorded",
            Some(receipt_path.clone()),
        ))
        .expect("recorded Mission Control Tier-4 smoke must pass completely in memory");

    assert!(report.cleanup_confirmed);
    assert_eq!(report.hello_service, "forge-hello-service");
    assert_eq!(report.hello_status, "ok");
    assert_eq!(report.health_report.helm.status, "deployed");
    assert_eq!(report.health_report.health.status, "healthy");
    assert_eq!(report.health_report.deployments.len(), 1);
    assert!(report.health_report.deployments[0].healthy);
    assert_eq!(report.health_report.pods.len(), 1);
    assert!(report.health_report.pods[0].healthy);
    assert_eq!(report.health_report.services.len(), 1);
    assert_eq!(
        report.health_report.services[0].ready_endpoints,
        vec!["10.42.0.10".to_string()]
    );
    assert_eq!(report.health_report.service_contracts.len(), 1);

    assert!(
        !cluster
            .namespaces()
            .contains(&"forge-hello-smoke-recorded".to_string()),
        "ephemeral namespace must be deleted on cleanup"
    );
    assert!(
        !cluster.has_release("forge-hello-smoke-recorded", "hello-smoke-recorded"),
        "Helm release must be uninstalled on cleanup"
    );
    let written_bytes = fs_ops
        .read_bytes(receipt_path)
        .expect("smoke receipt JSON must be written via FsOps");
    let written = String::from_utf8(written_bytes).expect("smoke receipt JSON must be UTF-8");
    assert!(written.contains("forge-hello-service"));
}

#[test]
fn tier4_recorded_in_memory_k3s_smoke_cleans_up_on_late_probe_failure() {
    let cfg = canonical_chart_config();
    let cluster = RecordedLiveSmokeCluster::new();
    cluster.set_fail_readyz(true);
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));

    let task = LiveK3sSmokeTask::new(
        cfg.helm,
        cluster.k3s(),
        cluster.helm(),
        cluster.http(),
        fs_ops,
    );
    let err = task
        .run(recorded_smoke_input(
            "hello-smoke-fail",
            "forge-hello-smoke-fail",
            None,
        ))
        .unwrap_err();
    assert!(matches!(err, K8sError::HttpProbe(msg) if msg.contains("/readyz")));

    assert!(
        !cluster
            .namespaces()
            .contains(&"forge-hello-smoke-fail".to_string()),
        "cleanup must delete ephemeral namespace after late probe failure"
    );
    assert!(
        !cluster.has_release("forge-hello-smoke-fail", "hello-smoke-fail"),
        "cleanup must uninstall release after late probe failure"
    );
}

#[test]
fn tier4_recorded_in_memory_k3s_smoke_rejects_unpinned_tag_before_cluster_io() {
    let cfg = canonical_chart_config();
    let cluster = RecordedLiveSmokeCluster::new();
    cluster.set_fail_template_latest_tag(true);
    let fs_ops: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));

    let task = LiveK3sSmokeTask::new(
        cfg.helm,
        cluster.k3s(),
        cluster.helm(),
        cluster.http(),
        fs_ops,
    );
    let err = task
        .run(recorded_smoke_input(
            "hello-smoke-unpinned",
            "forge-hello-smoke-unpinned",
            None,
        ))
        .unwrap_err();
    assert!(
        matches!(err, K8sError::ContractViolation(v) if v.iter().any(|s| s.contains(":latest")))
    );
    assert!(
        !cluster
            .events()
            .iter()
            .any(|e| e.starts_with("k3s:create-namespace") || e.starts_with("helm:upgrade-install")),
        "contract failure must stop before mutating the cluster"
    );
}

#[test]
fn a_healthy_reply_from_another_release_triggers_cleanup_without_a_passing_receipt() {
    use forge_core::io_client::IoClient;
    use forge_k8s::port::{HttpProbeRequest, HttpProbeResponse};
    use forge_k8s::recorded::RecordedHttpProbeClient;
    struct Stale(RecordedHttpProbeClient);
    impl IoClient for Stale {
        type Request = HttpProbeRequest;
        type Response = HttpProbeResponse;
        type Error = K8sError;
        fn execute(&self, r: HttpProbeRequest) -> Result<HttpProbeResponse, K8sError> {
            let hello = r.path == "/hello";
            let mut response = self.0.execute(r)?;
            if hello {
                let mut payload: serde_json::Value = serde_json::from_str(&response.body).unwrap();
                payload["release_id"] = "unrelated-release".into();
                response.body = payload.to_string();
            }
            Ok(response)
        }
    }
    let cluster = RecordedLiveSmokeCluster::new();
    let fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(MemoryFsClient::new()));
    let receipt = PathBuf::from("/receipts/stale.json");
    let task = LiveK3sSmokeTask::new(
        canonical_chart_config().helm,
        cluster.k3s(),
        cluster.helm(),
        Stale(cluster.http()),
        fs.clone(),
    );
    let result = task.run(recorded_smoke_input(
        "smoke-stale",
        "forge-hello-smoke-stale",
        Some(receipt.clone()),
    ));
    assert!(
        matches!(result,Err(K8sError::HttpProbe(ref detail)) if detail.contains("different release")),
        "{result:?}"
    );
    assert!(cluster
        .events()
        .iter()
        .any(|e| e.starts_with("k3s:delete-namespace")));
    assert!(fs.read_bytes(receipt).is_err());
}
