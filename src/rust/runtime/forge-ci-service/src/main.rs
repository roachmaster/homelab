//! Thin daemon entrypoint for `forge-ci-service`: loads typed JSON config + token,
//! freezes `forge-clients` and `forge-ci-service` registrations, and serves loopback HTTP
//! until SIGINT/SIGTERM.

use forge_ci::service::boot::register as register_service;
use forge_ci::service::config::{load_config_file, ServiceMode};
use forge_ci::service::http::token_fingerprint;
use forge_ci_common::native_policy::NATIVE_PROFILE;
use forge_ci_common::pipeline_policy::PIPELINE_PROFILE;
use forge_ci_common::stage1_evidence::Stage1EvidenceAppend;
use forge_ci_service::PgStage1EvidenceAppend;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::{FsConfig, FsOps, FsService, SystemFsClient};
use forge_clients::process::ProcessSessionConfig;
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use forge_postgres::PgConfig;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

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

fn stage1_config(fs: &impl FsOps) -> Result<Option<PgConfig>, String> {
    let setting =
        |name: &str| std::env::var(name).map_err(|_| format!("invalid or missing {name}"));
    let names = [
        "FORGE_VERIFIER_PGHOST",
        "FORGE_VERIFIER_PGDATABASE",
        "FORGE_VERIFIER_PGUSER",
        "FORGE_VERIFIER_DB_PASSWORD_FILE",
    ];
    if names.iter().all(|name| std::env::var_os(name).is_none()) {
        return Ok(None);
    }

    let [host, database, user, password_file] = names;
    let user = setting(user)?;
    if user != "forge_ci_verifier" {
        return Err("Stage-1 evidence requires FORGE_VERIFIER_PGUSER=forge_ci_verifier".into());
    }
    let mut config = PgConfig {
        host: setting(host)?,
        dbname: setting(database)?,
        user,
        ..PgConfig::new("mission-control")
    };
    let password = fs
        .read_bytes(PathBuf::from(setting(password_file)?))
        .map_err(|_| "could not read verifier database password file")?;
    let password = std::str::from_utf8(&password)
        .map_err(|_| "invalid verifier database password file")?
        .trim_end_matches(['\r', '\n']);
    if password.is_empty() {
        return Err("empty verifier database password file".into());
    }
    config.password = Some(password.to_owned());
    config.validate().map_err(|error| error.to_string())?;
    Ok(Some(config))
}

fn run_daemon() -> Result<(), String> {
    let cfg_path = parse_config_path()?;
    let fs = FsService::from_io(SystemFsClient::new(FsConfig::default()));
    let cfg = load_config_file(&fs, &cfg_path).map_err(|e| e.to_string())?;

    let facade_cfg = match cfg.mode {
        ServiceMode::Verification => FacadeConfig::empty()
            .with_fs(CoreMode::Production(FsConfig::default()))
            .with_process_session(CoreMode::Production(ProcessSessionConfig)),
        ServiceMode::Planning => FacadeConfig::empty(),
    };
    let facade_cfg = if cfg.order2_command.is_some() {
        facade_cfg.with_process(CoreMode::Production(
            forge_clients::process::Config::default(),
        ))
    } else {
        facade_cfg
    };
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{:?}", e.reason()))?
        .register(register_service(cfg.clone()).map_err(|e| e.to_string())?)
        .map_err(|e| format!("{:?}", e.reason()))?
        .freeze()
        .map_err(|e| format!("{:?}", e.reason()))?;

    let (((), facade_factory), svc_recipe) = frozen.into_factories();
    let facade = facade_factory.create().map_err(|e| e.to_string())?;
    let append: Option<Arc<dyn Stage1EvidenceAppend>> = match cfg.mode {
        ServiceMode::Verification => stage1_config(&fs)?
            .map(|config| Arc::new(PgStage1EvidenceAppend::new(config)) as Arc<_>),
        ServiceMode::Planning => None,
    };
    let mut runtime =
        forge_ci_service::boot::create(svc_recipe, facade, append).map_err(|e| e.to_string())?;

    let verifies = cfg.mode == ServiceMode::Verification;
    println!(
        "{}",
        serde_json::json!({
            "service": "forge-ci-service",
            "bind_addr": runtime.bound_addr().to_string(),
            "token_fingerprint": token_fingerprint(&cfg.bearer_token),
            "mode": cfg.mode,
            "pipeline_plan_profile": PIPELINE_PROFILE,
            "verification_profile": verifies.then_some(NATIVE_PROFILE),
            "policy_sha256": verifies.then_some(cfg.policy_sha256.as_str()),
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
