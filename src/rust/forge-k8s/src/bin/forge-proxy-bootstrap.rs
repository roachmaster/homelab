//! Init-container entry point. The shared base and mounts establish the trust roots.
use forge_clients::{
    boot::{FsCoreMode, ProcessCoreMode},
    fs::{FsConfig, FsService},
    process::{boot::Config, ProcessService},
    register, FacadeConfig,
};
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_k8s::agent_bundle::{stage_for_pod, Mounts};
use std::{process::ExitCode, sync::Arc};

fn start() -> Result<(), String> {
    let agent = std::env::var("FORGE_AGENT").map_err(|_| "missing FORGE_AGENT")?;
    let branch = std::env::var("FORGE_AGENT_BRANCH").map_err(|_| "missing FORGE_AGENT_BRANCH")?;
    let clients = register(
        FacadeConfig::default()
            .with_process(ProcessCoreMode::production(Config::default()))
            .with_fs(FsCoreMode::production(FsConfig::default())),
    )
    .map_err(|e| e.to_string())?;
    let registry = Registry::new()
        .register(clients)
        .map_err(|e| e.reason().to_string())?
        .freeze()
        .map_err(|e| e.reason().to_string())?;
    let facade = registry
        .into_factories()
        .1
        .create()
        .map_err(|e| e.to_string())?;
    let fs = FsService::new(facade.fs().map_err(|e| e.to_string())?.raw().clone());
    let proc = ProcessService::new(facade.process().map_err(|e| e.to_string())?.raw().clone());
    let selected = stage_for_pod(
        Arc::new(fs),
        Arc::new(proc),
        &agent,
        &branch,
        Mounts {
            distribution: "/distribution".as_ref(),
            binaries: "/workspace/binaries".as_ref(),
            selection: "/run/forge-version".as_ref(),
        },
    )
    .map_err(|err| err.to_string())?;
    if selected.degraded {
        eprintln!(
            "degraded binary refresh: using verified local version {}",
            selected.version
        )
    }
    println!("active proxy version {}", selected.version);
    Ok(())
}
fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
