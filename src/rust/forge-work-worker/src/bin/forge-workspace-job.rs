//! A checkout Job consumes a projected, lease-bound controller order. This
//! process has no database credentials, release rights, or publication token.
use forge_clients::{
    boot::{FsCoreMode, GitConfig, ProcessCoreMode},
    fs::FsConfig,
    git::GitPolicy,
    process::boot::Config,
    register, FacadeConfig,
};
use forge_core::task::Task;
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_work_worker::workspace_sync::{write_termination, WriterMessage};
use forge_work_worker::workspace_sync::{WorkspaceJobOrder, WorkspaceWriterTask};
use std::{env, fs::File, path::Path, process::ExitCode};

fn run() -> Result<WriterMessage, String> {
    let required = |name| env::var(name).map_err(|_| format!("missing {name}"));
    let order = WorkspaceJobOrder::read(
        File::open("/run/forge-job/order.json").map_err(|_| "missing workspace order")?,
        &required("FORGE_ROLE")?,
        &required("FORGE_AGENT")?,
        &required("FORGE_JOB_LEASE")?,
    )?;
    let config = FacadeConfig::empty()
        .with_process(ProcessCoreMode::production(Config::default()))
        .with_git(GitConfig::production(
            Config::default(),
            GitPolicy::default(),
        ))
        .with_fs(FsCoreMode::production(FsConfig::default()));
    let facade = Registry::new()
        .register(register(config).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?
        .freeze()
        .map_err(|e| e.to_string())?
        .into_factories()
        .1
        .create()
        .map_err(|e| e.to_string())?;
    WorkspaceWriterTask {
        git: facade.git().map_err(|e| e.to_string())?,
        fs: facade.fs().map_err(|e| e.to_string())?,
        checkout: Path::new("/workspace/homelab"),
        remote: "https://github.com/roachmaster/homelab.git",
        action: &required("FORGE_JOB_ACTION")?,
    }
    .run(order)
}
fn main() -> ExitCode {
    let result = run().and_then(|outcome| {
        let mut termination = File::options()
            .write(true)
            .open("/dev/termination-log")
            .map_err(|_| "cannot open workspace termination log".to_owned())?;
        write_termination(&outcome, &mut std::io::stdout().lock(), &mut termination)
            .map_err(str::to_owned)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("forge-workspace-job: {e}");
            ExitCode::FAILURE
        }
    }
}
