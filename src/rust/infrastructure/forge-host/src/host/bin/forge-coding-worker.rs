//! forge-coding-worker: the coding worker host process
//! (work_worker.py's main()).
//!
//! Loads the JSON config named by FORGE_CODING_WORKER_CONFIG,
//! composes the production factories over forge-postgres, installs
//! one process-owned SIGINT/SIGTERM handler feeding the factory
//! stop flag, and runs the worker until stopped.

#[path = "coding_defects.rs"]
mod coding_defects;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use forge_postgres::worker_composition::{
    coding_external_contexts, coding_peer_contexts, coding_review_contexts, coding_store_handles,
    coding_usage_poll_store,
};
use forge_work::worker::config::parse_config;
use forge_work::worker::cooldown::ProviderCooldownFactory;
use forge_work::worker::usage_composition::usage_collector_factory;
use forge_work::worker::worker::CodingWorkerFactory;

const CONFIG_ENV: &str = "FORGE_CODING_WORKER_CONFIG";
const DISPATCH_BASE_URL_ENV: &str = "FORGE_DISPATCH_BASE_URL";
const WORK_SUBMIT_TOKEN_FILE_ENV: &str = "FORGE_WORK_SUBMIT_TOKEN_FILE";
const WORK_POLICY_DIGEST_ENV: &str = "FORGE_WORK_POLICY_DIGEST";

fn load_defect_submit_config() -> Result<Option<coding_defects::DefectSubmitConfig>, String> {
    let dispatch_url = std::env::var(DISPATCH_BASE_URL_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty());
    let explicit_token_file = std::env::var_os(WORK_SUBMIT_TOKEN_FILE_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let workflow_policy_digest = std::env::var(WORK_POLICY_DIGEST_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty());

    match (dispatch_url, explicit_token_file) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(format!(
            "{DISPATCH_BASE_URL_ENV} is required when {WORK_SUBMIT_TOKEN_FILE_ENV} is set"
        )),
        (Some(dispatch_url), token_file) => {
            let token_file = match token_file {
                Some(path) => path,
                None => std::env::var_os("CREDENTIALS_DIRECTORY")
                    .filter(|value| !value.is_empty())
                    .map(|dir| PathBuf::from(dir).join("runner.token"))
                    .ok_or_else(|| {
                        format!(
                            "{WORK_SUBMIT_TOKEN_FILE_ENV} (or CREDENTIALS_DIRECTORY/runner.token) is required when {DISPATCH_BASE_URL_ENV} is set"
                        )
                    })?,
            };
            Ok(Some(coding_defects::DefectSubmitConfig {
                dispatch_url,
                token_file,
                workflow_policy_digest,
            }))
        }
    }
}

fn run() -> Result<(), String> {
    let path = std::env::var(CONFIG_ENV).map_err(|_| format!("{CONFIG_ENV} is not set"))?;
    let raw = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read worker config {path}: {error}"))?;
    let value: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|error| format!("worker config {path} is not valid JSON: {error}"))?;
    let mut config = parse_config(&value)
        .map_err(|error| format!("worker config {path} is invalid: {error}"))?;
    config.source_path = Some(PathBuf::from(&path));

    let mut factory = CodingWorkerFactory::new(config, Box::new(coding_store_handles))
        .map_err(|error| error.to_string())?;
    factory.collector_factory = Some(usage_collector_factory(Arc::new(|config| {
        coding_usage_poll_store(config)
    })));
    factory.cooldown_factory = Some(Box::new(|config| {
        Ok(ProviderCooldownFactory::new(config.clone()).create())
    }));
    factory.review_context_factory = Some(Box::new(coding_review_contexts));
    factory.peer_context_factory = Some(Box::new(coding_peer_contexts));
    factory.external_context_factory = Some(Box::new(coding_external_contexts));
    #[cfg(not(feature = "jetstream"))]
    if std::env::var_os("FORGE_WORKER_JETSTREAM_URL").is_some() {
        return Err("this worker build has no JetStream support".into());
    }
    #[cfg(feature = "jetstream")]
    if let Ok(endpoint) = std::env::var("FORGE_WORKER_JETSTREAM_URL") {
        let credentials = std::env::var_os("FORGE_WORKER_JETSTREAM_CREDENTIAL_DIR")
            .map(PathBuf::from)
            .ok_or("FORGE_WORKER_JETSTREAM_CREDENTIAL_DIR is required")?;
        factory.delivery_factory = Some(Box::new(move |config| {
            Ok(Box::new(
                forge_postgres::jetstream_worker::WorkerDelivery::connect(
                    config,
                    &endpoint,
                    &credentials,
                )?,
            ))
        }));
    }

    // Exactly one process-owned signal listener (the forge-agent
    // pattern): SIGINT/SIGTERM set the factory stop flag.
    let stop = factory.stop.clone();
    let signal_stop = stop.clone();
    if ctrlc::set_handler(move || signal_stop.set()).is_err() {
        return Err("cannot install process shutdown handler".to_string());
    }

    let mut worker = factory.create().map_err(|error| error.to_string())?;
    let defect_submit = load_defect_submit_config()?;
    let defects = coding_defects::DefectLoop::prepare(&factory.config, defect_submit)?;
    let background = defects.map(|defects| defects.spawn(stop.clone()));
    worker.run_forever();
    stop.set();
    if let Some(background) = background {
        background
            .join()
            .map_err(|_| "defect consumer stopped unexpectedly")?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("forge-coding-worker: {error}");
            ExitCode::FAILURE
        }
    }
}
