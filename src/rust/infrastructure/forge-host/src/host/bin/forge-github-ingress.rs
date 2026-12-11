//! Peer edge HTTP webhook ingress daemon (`forge-github-ingress`).
//!
//! Terminates GitHub `X-Hub-Signature-256` webhooks (`<= 256 KiB`), enforces
//! edge `X-GitHub-Delivery` UUID replay rejection and `204` branch-deletion /
//! `ping` / unwatched-ref filtering, and forwards qualifying watched `push`
//! events strictly through `POST /forge/v1/dispatch` (`git.github.event.ingest@1`).

use forge_host::github_ingress_http::{
    GitHubIngressHttpConfig, GitHubIngressHttpServer, UreqFrontDoorClient,
};
use forge_work::github_ingress::GitHubWebhookAdapter;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

const CONFIG_ENV: &str = "FORGE_ROLE_CONFIG";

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
    let cfg = GitHubIngressHttpConfig::from_json_bytes(&raw)?;
    if cli.validate_only {
        return Ok(());
    }

    let webhook_cfg = cfg.load_webhook_config()?;
    let client = UreqFrontDoorClient::new(
        cfg.dispatch_base_url.clone(),
        Duration::from_secs(cfg.dispatch_timeout_secs),
    );
    let adapter = Arc::new(
        GitHubWebhookAdapter::new(webhook_cfg, client).map_err(|e| e.to_string())?,
    );
    let server = Arc::new(GitHubIngressHttpServer::bind(cfg.bind_addr, adapter)?);
    let srv_shutdown = Arc::clone(&server);
    ctrlc::set_handler(move || srv_shutdown.shutdown())
        .map_err(|_| "failed to install SIGINT/SIGTERM handler".to_owned())?;

    server.serve_until_shutdown();
    Ok(())
}

fn main() -> ExitCode {
    if std::env::args().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: forge-github-ingress [--validate-config] [--config PATH]\n\
             Verifies GitHub X-Hub-Signature-256 webhooks and forwards watched\n\
             push events through POST /forge/v1/dispatch (git.github.event.ingest@1)."
        );
        return ExitCode::SUCCESS;
    }
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("forge-github-ingress: {err}");
            ExitCode::FAILURE
        }
    }
}
