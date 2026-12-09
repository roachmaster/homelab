//! Thin native macOS composition root for `forge-mac-node` operating through
//! `PreparedGroup`, `Registry::freeze()`, `FacadeProvider`, rooted `FsConfig`, and `Singleton`.

use forge_clients::boot::{FsCoreMode, ProcessCoreMode};
use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
use forge_clients::process::boot::Config as ProcessConfig;
use forge_clients::process::{ProcessOps, ProcessService};
use forge_clients::{register as register_clients, FacadeConfig};
use forge_core::bootstrap::Registry;
use forge_core::command::{validate_descriptors, DescribeCommand};
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_k8s::describe::K8sCommandCatalog;
use forge_k8s::mac_node::{
    register_mac_node, MacNodeConfig, MacNodeServer, TlsMacKubeClient,
};
use forge_k8s::port::StdSleeper;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

const DEFAULT_SERVE_MAX_PROBE_RETRIES: u32 = 30;

fn usage() -> &'static str {
    "Usage:
  forge-mac-node describe
  forge-mac-node validate-config <mac-node.yaml>
  forge-mac-node once --config <mac-node.yaml>
  forge-mac-node serve --config <mac-node.yaml>"
}

fn flag_value<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|w| w[0] == key).map(|w| w[1].as_str())
}

fn load_config(host_fs: &dyn FsOps, path: &str) -> Result<MacNodeConfig, String> {
    let bytes = host_fs
        .read_bytes(PathBuf::from(path))
        .map_err(|e| e.to_string())?;
    let raw = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    MacNodeConfig::from_yaml_str(&raw).map_err(|e| e.to_string())
}

fn assemble_server(
    config: MacNodeConfig,
    host_fs: Arc<dyn FsOps>,
) -> Result<MacNodeServer<TlsMacKubeClient>, String> {
    let clients_cfg = FacadeConfig::default()
        .with_process(ProcessCoreMode::production(ProcessConfig::default()))
        .with_fs(FsCoreMode::production(FsConfig::with_root(
            config.resolved_outbox_dir(),
        )));
    let clients_group = register_clients(clients_cfg).map_err(|e| e.to_string())?;
    let mac_group = register_mac_node(config).map_err(|e| e.to_string())?;

    let frozen = Registry::new()
        .register(clients_group)
        .map_err(|r| r.reason().to_string())?
        .register(mac_group)
        .map_err(|r| r.reason().to_string())?
        .freeze()
        .map_err(|f| f.reason().to_string())?;

    let (((), facade_factory), mac_factories) = frozen.into_factories();
    let facade = facade_factory.create().map_err(|e| e.to_string())?;

    let proc_ops: Arc<dyn ProcessOps> = Arc::new(ProcessService::new(Arc::clone(
        facade.process().map_err(|e| e.to_string())?.raw(),
    )));
    let outbox_fs: Arc<dyn FsOps> = Arc::new(FsService::new(Arc::clone(
        facade.fs().map_err(|e| e.to_string())?.raw(),
    )));

    let kube_provider = Singleton::new(
        mac_factories
            .kube
            .bind(Arc::clone(&host_fs))
            .create()
            .map_err(|e| e.to_string())?,
    );
    let kube = kube_provider.acquire().unwrap().clone();

    let server_provider = Singleton::new(
        mac_factories
            .server
            .bind(kube, proc_ops, outbox_fs, host_fs)
            .create()
            .map_err(|e| e.to_string())?,
    );
    let server = server_provider.acquire().unwrap().clone();
    Ok(server)
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(usage().to_string());
    };
    if matches!(cmd, "-h" | "--help") {
        println!("{}", usage());
        return Ok(());
    }
    if cmd == "describe" {
        let catalog = K8sCommandCatalog;
        validate_descriptors(catalog.descriptors()).map_err(|e| e.to_string())?;
        let rows: Vec<serde_json::Value> = catalog
            .descriptors()
            .iter()
            .filter(|d| d.name.starts_with("k3s.mac_node"))
            .map(|d| serde_json::json!({ "name": d.name, "help": d.help, "arg_count": d.arguments.len() }))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
        );
        return Ok(());
    }

    let host_fs: Arc<dyn FsOps> = Arc::new(FsService::from_io(SystemFsClient::new(
        FsConfig::default(),
    )));
    match cmd {
        "validate-config" => {
            let path = args.get(1).ok_or_else(|| usage().to_string())?;
            let cfg = load_config(host_fs.as_ref(), path)?;
            let repos: Vec<&str> = cfg.repos.iter().map(|r| r.name.as_str()).collect();
            println!(
                "valid mac-node config: node={} namespace={} outbox={} repos=[{}]",
                cfg.node_name,
                cfg.egress_namespace,
                cfg.resolved_outbox_dir().display(),
                repos.join(", ")
            );
        }
        "once" => {
            let path = flag_value(&args, "--config").ok_or("missing --config <mac-node.yaml>")?;
            let cfg = load_config(host_fs.as_ref(), path)?;
            let server = assemble_server(cfg, host_fs)?;
            let (startup, turns) = server
                .serve_bounded(Some(1), &StdSleeper)
                .map_err(|e| e.to_string())?;
            let summary = serde_json::json!({
                "startup": startup,
                "turn": turns.into_iter().next(),
            });
            println!(
                "{}",
                serde_json::to_string_pretty(&summary).map_err(|e| e.to_string())?
            );
        }
        "serve" => {
            let path = flag_value(&args, "--config").ok_or("missing --config <mac-node.yaml>")?;
            let cfg = load_config(host_fs.as_ref(), path)?;
            let server = assemble_server(cfg, host_fs)?;
            let _ = server
                .serve_resilient(None, DEFAULT_SERVE_MAX_PROBE_RETRIES, &StdSleeper)
                .map_err(|e| e.to_string())?;
        }
        _ => return Err(usage().to_string()),
    }
    Ok(())
}

fn main() -> ExitCode {
    if let Err(err) = run() {
        eprintln!("forge-mac-node: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
