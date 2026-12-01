//! Thin daemon entrypoint for `forge-ci-service`: loads typed JSON config + token,
//! freezes `forge-clients` and `forge-ci-service` registrations, and serves loopback HTTP
//! until SIGINT/SIGTERM.

use forge_ci_service::boot::{register as register_service, RunningCiService};
use forge_ci_service::config::ServiceConfig;
use forge_ci_service::http::token_fingerprint;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
use forge_clients::process::ProcessSessionConfig;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use forge_jenkins::native_policy::{native_policy_sha256, NATIVE_PROFILE};
use forge_jenkins::strict_json::strict_parse;
use serde::Deserialize;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfigFile {
    bind_addr: SocketAddr,
    state_dir: PathBuf,
    #[serde(default)]
    results_root: Option<PathBuf>,
    check_command: Vec<String>,
    #[serde(default)]
    token_file: Option<PathBuf>,
    #[serde(default = "default_timeout")]
    timeout_seconds: u64,
    #[serde(default = "default_max_output")]
    max_output_bytes: usize,
    #[serde(default = "default_max_history")]
    max_history_entries: usize,
    #[serde(default = "default_grace")]
    shutdown_grace_seconds: u64,
}

fn default_timeout() -> u64 {
    3600
}

fn default_max_output() -> usize {
    8 * 1024 * 1024
}

fn default_max_history() -> usize {
    200
}

fn default_grace() -> u64 {
    5
}

fn parse_config_path() -> Result<PathBuf, String> {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        if arg == "--config" {
            let path = args
                .next()
                .map(PathBuf::from)
                .ok_or_else(|| "--config requires a path".to_string())?;
            if let Some(extra) = args.next() {
                return Err(format!("unexpected argument: {extra}"));
            }
            return Ok(path);
        }
        return Err(format!("unexpected argument: {arg}"));
    }
    std::env::var("FORGE_CI_SERVICE_CONFIG")
        .map(PathBuf::from)
        .map_err(|_| "pass --config <path> or set FORGE_CI_SERVICE_CONFIG".to_string())
}

fn load_config(fs: &dyn FsOps, path: PathBuf) -> Result<ServiceConfig, String> {
    let raw = fs
        .read_bytes(path)
        .map_err(|e| format!("read config: {e}"))?;
    let val = strict_parse(&raw).map_err(|e| format!("strict config JSON: {e}"))?;
    let file_cfg: RawConfigFile =
        serde_json::from_value(val).map_err(|e| format!("invalid config fields: {e}"))?;
    let bearer_token = if let Some(tok_path) = file_cfg.token_file {
        let bytes = fs
            .read_bytes(tok_path)
            .map_err(|e| format!("read token_file: {e}"))?;
        String::from_utf8(bytes)
            .map_err(|_| "token_file must be valid UTF-8".to_string())?
            .trim()
            .to_string()
    } else {
        std::env::var("FORGE_CI_SERVICE_TOKEN")
            .map_err(|_| "token_file or FORGE_CI_SERVICE_TOKEN is required".to_string())?
            .trim()
            .to_string()
    };
    let cfg = ServiceConfig {
        bind_addr: file_cfg.bind_addr,
        bearer_token,
        state_dir: file_cfg.state_dir,
        results_root: file_cfg.results_root,
        check_command: file_cfg.check_command,
        timeout_seconds: file_cfg.timeout_seconds,
        max_output_bytes: file_cfg.max_output_bytes,
        max_history_entries: file_cfg.max_history_entries,
        shutdown_grace_seconds: file_cfg.shutdown_grace_seconds,
    };
    cfg.validate().map_err(|e| e.to_string())?;
    Ok(cfg)
}

fn run_daemon() -> Result<(), String> {
    let cfg_path = parse_config_path()?;
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let cfg = load_config(&fs, cfg_path)?;

    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Production(FsConfig::default()))
        .with_process_session(CoreMode::Production(ProcessSessionConfig));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{:?}", e.reason()))?
        .register(register_service(cfg.clone()).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{:?}", e.reason()))?
        .freeze()
        .map_err(|e| format!("{:?}", e.reason()))?;

    let (((), facade_factory), svc_recipe) = frozen.into_factories();
    let facade = facade_factory.create().map_err(|e| e.to_string())?;
    let mut runtime: RunningCiService = svc_recipe
        .bind(facade)
        .create()
        .map_err(|e| e.to_string())?;

    println!(
        "{}",
        serde_json::json!({
            "service": "forge-ci-service",
            "bind_addr": runtime.bound_addr().to_string(),
            "token_fingerprint": token_fingerprint(&cfg.bearer_token),
            "verification_profile": NATIVE_PROFILE,
            "policy_sha256": native_policy_sha256(),
        })
    );

    let stop = Arc::new(AtomicBool::new(false));
    let sig_stop = Arc::clone(&stop);
    ctrlc::set_handler(move || {
        sig_stop.store(true, Ordering::SeqCst);
    })
    .map_err(|e| format!("install signal handler: {e}"))?;

    while !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(50));
    }
    runtime.stop();
    Ok(())
}

fn main() -> ExitCode {
    if let Err(err) = run_daemon() {
        eprintln!("forge-ci-service: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
