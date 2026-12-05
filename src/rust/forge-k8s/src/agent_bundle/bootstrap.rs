//! Production composition shared by the init-container entry and component tests.
use super::{stage_for_pod, Mounts, SelectedBundle};
use forge_clients::{
    boot::{FsCoreMode, ProcessCoreMode},
    fs::{FsConfig, FsService},
    process::{boot::Config, ProcessService},
    register, FacadeConfig,
};
use forge_core::{bootstrap::Registry, provider::Factory};
use std::{io::Write, sync::Arc};

/// Construct both system I/O ports and stage the exact bundle used by this Pod.
pub fn bootstrap_pod(
    agent: &str,
    branch: &str,
    mounts: Mounts<'_>,
    warnings: &mut dyn Write,
) -> Result<SelectedBundle, String> {
    let (fs, proc) = clients()?;
    let selected = stage_for_pod(Arc::new(fs), Arc::new(proc), agent, branch, mounts)
        .map_err(|err| err.to_string())?;
    if selected.degraded {
        writeln!(
            warnings,
            "degraded binary refresh: using verified local version {}",
            selected.version
        )
        .map_err(|err| err.to_string())?;
    }
    Ok(selected)
}

fn clients() -> Result<(FsService, ProcessService), String> {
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
    Ok((fs, proc))
}
pub fn bootstrap_writer(agent: &str, branch: &str, mounts: Mounts<'_>) -> Result<String, String> {
    if branch != format!("feature/{agent}") {
        return Err("wrong writer branch".into());
    }
    let (fs, process) = clients()?;
    let bundle = super::AgentBundle::new(
        Arc::new(fs),
        Arc::new(process),
        mounts.distribution.into(),
        mounts.binaries.into(),
        agent,
    )
    .map_err(|e| e.to_string())?;
    bundle
        .stage_writer(mounts.selection)
        .map_err(|e| e.to_string())
}
