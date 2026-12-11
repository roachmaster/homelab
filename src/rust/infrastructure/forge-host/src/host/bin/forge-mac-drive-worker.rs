//! `forge-mac-drive-worker`: Mac mini host daemon pulling `mac-drive-ingest` notifications
//! from NATS JetStream (`FORGE_TASKS`), executing verified Google Drive packet pipelines,
//! pushing target git branches, and settling terminal state + `FORGE_WORKSPACES` return wakeups.

use forge_clients::fs::{FsConfig, FsService, SystemFsClient};
use forge_host::mac_drive::{
    HttpDrivePacketClient, JetStreamMacDriveBroker, MacDriveIngestWorker, MacDriveTurnOutcome,
    MacDriveWorkerConfig,
};
use forge_work::worker::drive_ingest::{DrivePacketPodExecutor, SystemDriveIngestProcess};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const CONFIG_ENV: &str = "FORGE_MAC_DRIVE_WORKER_CONFIG";

struct CliArgs {
    config_path: PathBuf,
    validate_only: bool,
}

fn parse_cli_args() -> Result<CliArgs, String> {
    let mut args = std::env::args_os().skip(1);
    let mut config_path = None;
    let mut validate_only = false;
    while let Some(flag) = args.next() {
        match flag.to_str() {
            Some("--config") => {
                if config_path.is_some() {
                    return Err("repeated --config argument".into());
                }
                let val = args.next().ok_or("missing path after --config")?;
                config_path = Some(PathBuf::from(val));
            }
            Some("--validate-config") => {
                validate_only = true;
            }
            _ => return Err("expected [--validate-config] [--config PATH]".into()),
        }
    }
    let resolved = match config_path {
        Some(path) => path,
        None => std::env::var_os(CONFIG_ENV)
            .map(PathBuf::from)
            .ok_or_else(|| format!("pass --config PATH or set {CONFIG_ENV}"))?,
    };
    Ok(CliArgs {
        config_path: resolved,
        validate_only,
    })
}

fn run() -> Result<(), String> {
    let cli = parse_cli_args()?;
    let raw = std::fs::read(&cli.config_path)
        .map_err(|e| format!("cannot read config `{}`: {e}", cli.config_path.display()))?;
    let cfg = MacDriveWorkerConfig::from_json_bytes(&raw)?;
    if cli.validate_only {
        return Ok(());
    }

    // No root jail: the daemon reads the Drive mount, the git mirror, and the
    // scratch worktree, which are three disjoint absolute trees.
    let fs_client = SystemFsClient::new(FsConfig::default());
    let executor = DrivePacketPodExecutor::new(
        cfg.executor,
        FsService::from_io(fs_client),
        SystemDriveIngestProcess,
    )?;
    let broker = JetStreamMacDriveBroker::new(&cfg.jetstream_url, &cfg.jetstream_credential_dir);
    let client = HttpDrivePacketClient::new(&cfg.dispatch_url, &cfg.credential_file);
    let mut worker = MacDriveIngestWorker::new(
        broker,
        client,
        executor,
        cfg.lease_ttl_secs,
        Duration::from_millis(cfg.pull_wait_ms),
        cfg.poll_when_idle,
    );

    let stop = Arc::new(AtomicBool::new(false));
    let signal_stop = Arc::clone(&stop);
    ctrlc::set_handler(move || signal_stop.store(true, Ordering::SeqCst))
        .map_err(|_| "cannot install SIGINT/SIGTERM handler")?;

    while !stop.load(Ordering::SeqCst) {
        match worker.run_once() {
            Ok(
                MacDriveTurnOutcome::Executed { .. }
                | MacDriveTurnOutcome::ResolvedDuplicate { .. },
            ) => {
                continue;
            }
            Ok(MacDriveTurnOutcome::Idle | MacDriveTurnOutcome::DeferredActiveLease { .. }) => {
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(err) => {
                eprintln!("forge-mac-drive-worker turn error: {err}");
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("forge-mac-drive-worker: {err}");
            ExitCode::FAILURE
        }
    }
}
