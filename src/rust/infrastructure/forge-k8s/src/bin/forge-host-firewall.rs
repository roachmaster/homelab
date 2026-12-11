//! Reconcile the declared Mission Control host firewall through `nft`.

use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
use forge_clients::process::{
    boot::Config as ProcessConfig, ProcessOps, ProcessService, SystemProcessClient,
};
use forge_k8s::host_firewall::{load_policy, reconcile, HostFirewallError};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

fn usage() -> &'static str {
    "Usage:
  forge-host-firewall reconcile --policy <host-firewall.yaml>
  forge-host-firewall run --policy <host-firewall.yaml> --interval-secs <secs>"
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
    let host_fs: Arc<dyn FsOps> =
        Arc::new(FsService::from_io(SystemFsClient::new(FsConfig::default())));
    let proc: Arc<dyn ProcessOps> = Arc::new(ProcessService::from_io(SystemProcessClient::new(
        ProcessConfig::default(),
    )));
    match cmd {
        "reconcile" => {
            let path = flag(&args[1..], "--policy")?;
            let report = once(host_fs.as_ref(), proc.as_ref(), &path)?;
            println!(
                "{}",
                serde_json::to_string(&report).map_err(|e| e.to_string())?
            );
        }
        "run" => {
            let path = flag(&args[1..], "--policy")?;
            let interval = flag(&args[1..], "--interval-secs")?;
            let secs: u64 = interval
                .parse()
                .map_err(|_| format!("invalid interval `{interval}`"))?;
            if secs == 0 {
                return Err("interval must be at least one second".into());
            }
            loop {
                let report = once(host_fs.as_ref(), proc.as_ref(), &path)?;
                println!(
                    "{}",
                    serde_json::to_string(&report).map_err(|e| e.to_string())?
                );
                thread::sleep(Duration::from_secs(secs));
            }
        }
        _ => return Err(usage().to_string()),
    }
    Ok(())
}

fn once(
    fs: &dyn FsOps,
    proc: &dyn ProcessOps,
    path: &str,
) -> Result<forge_k8s::host_firewall::ReconcileReport, String> {
    let bytes = fs
        .read_bytes(PathBuf::from(path))
        .map_err(|e| e.to_string())?;
    let text = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    let policy = load_policy(&text).map_err(|e| e.to_string())?;
    reconcile(proc, &policy).map_err(explain)
}

fn explain(err: HostFirewallError) -> String {
    err.to_string()
}

fn flag<'a>(args: &'a [String], name: &str) -> Result<&'a str, String> {
    let idx = args
        .iter()
        .position(|arg| arg == name)
        .ok_or_else(|| format!("missing {name}\n\n{}", usage()))?;
    args.get(idx + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("missing value for {name}"))
}

fn main() -> ExitCode {
    if let Err(err) = run() {
        eprintln!("forge-host-firewall: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
