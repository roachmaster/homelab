//! Pure-Rust terminal-pod reaper entrypoint (`forge-pod-gc`) for K3s `CronJob` sweeps.

use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
use forge_core::command::{validate_descriptors, DescribeCommand};
use forge_core::task::Task;
use forge_k8s::describe::K8sCommandCatalog;
use forge_k8s::pod_gc::{PodGcConfig, PodGcInput, PodGcTask, TlsPodGcKubeClient};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn usage() -> &'static str {
    "Usage:
  forge-pod-gc describe
  forge-pod-gc validate-config <pod-gc.yaml>
  forge-pod-gc reap [--config <pod-gc.yaml>] [--namespaces <ns1,ns2,...>] \
[--failed-min-age-secs <secs>] [--succeeded-min-age-secs <secs>] \
[--workspace-writer-min-age-secs <secs>] [--max-deletes <count>] \
[--list-page-limit <count>] [--dry-run|--enforce]"
}

fn parse_u64_flag(flag: &str, raw: &str) -> Result<u64, String> {
    raw.parse::<u64>()
        .map_err(|_| format!("invalid integer `{raw}` for {flag}"))
}

fn load_config(host_fs: &dyn FsOps, path: &str) -> Result<PodGcConfig, String> {
    let bytes = host_fs
        .read_bytes(PathBuf::from(path))
        .map_err(|e| e.to_string())?;
    let raw = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    PodGcConfig::from_yaml_str(&raw).map_err(|e| e.to_string())
}

fn parse_reap_config(host_fs: &dyn FsOps, args: &[String]) -> Result<PodGcConfig, String> {
    let mut cfg = if let Some(idx) = args.iter().position(|a| a == "--config") {
        let path = args
            .get(idx + 1)
            .ok_or_else(|| "missing path after --config".to_string())?;
        load_config(host_fs, path)?
    } else {
        PodGcConfig::default()
    };

    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "--config" => {
                i += 2;
            }
            "--api-server-url" => {
                let val = args
                    .get(i + 1)
                    .ok_or("missing value for --api-server-url")?;
                cfg.api_server_url = val.clone();
                i += 2;
            }
            "--ca-cert" => {
                let val = args.get(i + 1).ok_or("missing value for --ca-cert")?;
                cfg.ca_cert_path = PathBuf::from(val);
                i += 2;
            }
            "--bearer-token" => {
                let val = args.get(i + 1).ok_or("missing value for --bearer-token")?;
                cfg.bearer_token_path = PathBuf::from(val);
                i += 2;
            }
            "--namespaces" => {
                let val = args.get(i + 1).ok_or("missing value for --namespaces")?;
                cfg.namespaces = val
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                i += 2;
            }
            "--failed-min-age-secs" => {
                let val = args
                    .get(i + 1)
                    .ok_or("missing value for --failed-min-age-secs")?;
                cfg.failed_min_age_secs = parse_u64_flag("--failed-min-age-secs", val)?;
                i += 2;
            }
            "--succeeded-min-age-secs" => {
                let val = args
                    .get(i + 1)
                    .ok_or("missing value for --succeeded-min-age-secs")?;
                cfg.succeeded_min_age_secs = parse_u64_flag("--succeeded-min-age-secs", val)?;
                i += 2;
            }
            "--workspace-writer-min-age-secs" => {
                let val = args
                    .get(i + 1)
                    .ok_or("missing value for --workspace-writer-min-age-secs")?;
                cfg.workspace_writer_min_age_secs =
                    parse_u64_flag("--workspace-writer-min-age-secs", val)?;
                i += 2;
            }
            "--max-deletes" => {
                let val = args.get(i + 1).ok_or("missing value for --max-deletes")?;
                cfg.max_deletes_per_run = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid integer `{val}` for --max-deletes"))?;
                i += 2;
            }
            "--list-page-limit" => {
                let val = args
                    .get(i + 1)
                    .ok_or("missing value for --list-page-limit")?;
                cfg.list_page_limit = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid integer `{val}` for --list-page-limit"))?;
                i += 2;
            }
            "--dry-run" => {
                cfg.dry_run = true;
                i += 1;
            }
            "--enforce" => {
                cfg.dry_run = false;
                i += 1;
            }
            other => return Err(format!("unknown flag `{other}`\n\n{}", usage())),
        }
    }
    cfg.validate().map_err(|e| e.to_string())?;
    Ok(cfg)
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
            .filter(|d| d.name.starts_with("k3s.pod_gc"))
            .map(|d| {
                serde_json::json!({
                    "name": d.name,
                    "help": d.help,
                    "arg_count": d.arguments.len(),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
        );
        return Ok(());
    }

    let host_fs: Arc<dyn FsOps> =
        Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default())));
    match cmd {
        "validate-config" => {
            let path = args.get(1).ok_or_else(|| usage().to_string())?;
            let cfg = load_config(host_fs.as_ref(), path)?;
            println!(
                "valid pod-gc config: namespaces=[{}] failed={}s succeeded={}s writer_lease={}s",
                cfg.namespaces.join(", "),
                cfg.failed_min_age_secs,
                cfg.succeeded_min_age_secs,
                cfg.workspace_writer_min_age_secs
            );
        }
        "reap" => {
            if args[1..]
                .iter()
                .any(|a| matches!(a.as_str(), "-h" | "--help"))
            {
                println!("{}", usage());
                return Ok(());
            }
            let cfg = parse_reap_config(host_fs.as_ref(), &args[1..])?;
            let now_unix_secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| format!("system clock precedes UNIX_EPOCH: {e}"))?
                .as_secs();
            let client =
                TlsPodGcKubeClient::from_config(cfg.clone(), host_fs).map_err(|e| e.to_string())?;
            let task = PodGcTask::new(cfg, client).map_err(|e| e.to_string())?;
            let report = task
                .run(PodGcInput { now_unix_secs })
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        }
        _ => return Err(usage().to_string()),
    }
    Ok(())
}

fn main() -> ExitCode {
    if let Err(err) = run() {
        eprintln!("forge-pod-gc: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
