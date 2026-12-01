//! Tier 4 gated live k3s smoke verification (explicit opt-in, outside `make ci`).
//!
//! Invoke with:
//! `FORGE_K8S_LIVE_SMOKE=1 FORGE_HELLO_PROBE_HOST=<host> FORGE_HELLO_PROBE_PORT=<port> \
//!  cargo test --manifest-path src/rust/Cargo.toml --offline --locked -p forge-k8s --test live_k3s_smoke -- --ignored`

use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
use forge_clients::process::boot::Config as ProcessConfig;
use forge_clients::process::{ProcessOps, ProcessService, SystemProcessClient};
use forge_core::task::Task;
use forge_k8s::config::K8sConfig;
use forge_k8s::error::K8sError;
use forge_k8s::port::{CliHelmClient, CliK3sClient, TcpHttpProbeClient};
use forge_k8s::verify::smoke::{LiveK3sSmokeInput, LiveK3sSmokeTask};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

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
    cfg.helm.chart_root = repo.join("deploy/k8s/charts");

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

    let host = std::env::var("FORGE_HELLO_PROBE_HOST").unwrap_or_else(|_| "127.0.0.1".into());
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
        set_string_values: BTreeMap::new(),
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
