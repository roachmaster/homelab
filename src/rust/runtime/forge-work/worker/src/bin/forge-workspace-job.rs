//! A checkout Job consumes a projected, lease-bound controller order. This
//! process has no database credentials or upper-branch release rights; when
//! `FORGE_JOB_ACTION=publish` is admitted with a verified receipt grant, it
//! pushes strictly to the assigned `refs/heads/feature/<agent>` ref using
//! `--force-with-lease`.
use forge_clients::{
    boot::{FsCoreMode, GitConfig, ProcessCoreMode},
    fs::FsConfig,
    git::GitPolicy,
    process::boot::Config,
    register, FacadeConfig,
};
use forge_core::task::Task;
use forge_core::{bootstrap::Registry, provider::Factory};
use forge_work::worker::workspace_sync::{
    write_termination, FilePublishReceiptAuthority, VerifiedPublishReceipt, WorkspaceJobOrder,
    WorkspaceWriterTask, WriterMessage,
};
use std::{
    env,
    fs::File,
    path::{Path, PathBuf},
    process::ExitCode,
};

fn read_order(input: impl std::io::Read) -> Result<WorkspaceJobOrder, String> {
    let required = |name| env::var(name).map_err(|_| format!("missing {name}"));
    WorkspaceJobOrder::read(
        input,
        &required("FORGE_ROLE")?,
        &required("FORGE_AGENT")?,
        &required("FORGE_JOB_LEASE")?,
        &required("FORGE_JOB_UID")?,
        &required("FORGE_POD_UID")?,
    )
}
fn freeze_grant() -> Result<(), String> {
    use forge_work::worker::workspace_sync::MAX_PROJECTED_BYTES;
    use std::io::Read;
    loop {
        let mut bytes = vec![];
        match File::open("/run/forge-projected/order.json") {
            Ok(f) => {
                f.take(MAX_PROJECTED_BYTES as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "cannot read projected grant")?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("cannot open projected grant".into()),
        }
        if let Ok(order) = read_order(bytes.as_slice()) {
            if order.kind() == "Publish" {
                let Some(grant) = order.publish_grant() else {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    continue;
                };
                let mut receipt_bytes = vec![];
                match File::open("/run/forge-projected/verified-receipt.json") {
                    Ok(f) => {
                        f.take(MAX_PROJECTED_BYTES as u64 + 1)
                            .read_to_end(&mut receipt_bytes)
                            .map_err(|_| "cannot read projected publish receipt")?;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        continue;
                    }
                    Err(_) => return Err("cannot open projected publish receipt".into()),
                }
                if receipt_bytes.len() > MAX_PROJECTED_BYTES {
                    return Err("oversized projected publish receipt".into());
                }
                let Ok(verified) = serde_json::from_slice::<VerifiedPublishReceipt>(&receipt_bytes)
                else {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    continue;
                };
                if verified
                    .validate_for(order.assignment(), order.main(), order.lease(), grant)
                    .is_err()
                {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    continue;
                }
                std::fs::write("/run/forge-job/verified-receipt.next", &receipt_bytes)
                    .map_err(|_| "cannot stage private publish receipt")?;
                std::fs::rename(
                    "/run/forge-job/verified-receipt.next",
                    "/run/forge-job/verified-receipt.json",
                )
                .map_err(|_| "cannot freeze private publish receipt")?;
            }
            std::fs::write("/run/forge-job/order.next", &bytes)
                .map_err(|_| "cannot stage private grant")?;
            return std::fs::rename("/run/forge-job/order.next", "/run/forge-job/order.json")
                .map_err(|_| "cannot freeze private grant".into());
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}
fn run() -> Result<WriterMessage, String> {
    let required = |name| env::var(name).map_err(|_| format!("missing {name}"));
    let order = read_order(
        File::open("/run/forge-job/order.json").map_err(|_| "missing frozen workspace grant")?,
    )?;
    let config = FacadeConfig::empty()
        .with_process(ProcessCoreMode::production(Config::default()))
        .with_git(GitConfig::production(
            Config::default(),
            GitPolicy {
                workspace_reader: true,
                // The muse writer runs as root (PR #77) over a checkout the
                // previous uid-1000 writer created; without this, git refuses
                // the checkout with exit 128 (dubious ownership).
                trusted_directory: Some(PathBuf::from("/workspace/homelab")),
                ..GitPolicy::default()
            },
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
    let action = required("FORGE_JOB_ACTION")?;
    let fs = facade.fs().map_err(|e| e.to_string())?;
    let task = WorkspaceWriterTask {
        git: facade.git().map_err(|e| e.to_string())?,
        fs,
        evidence: Path::new("/run/forge-reports"),
        checkout: Path::new("/workspace/homelab"),
        remote: "https://github.com/roachmaster/homelab.git",
        action: &action,
    };
    if action == "publish" {
        let authority = FilePublishReceiptAuthority::new(
            fs,
            PathBuf::from("/run/forge-job/verified-receipt.json"),
        );
        task.run_with_publish_authority(order, &authority)
    } else {
        task.run(order)
    }
}
fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--await-grant"] {
        return match freeze_grant() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if !args.is_empty() {
        return ExitCode::FAILURE;
    }
    let result = run().and_then(|outcome| {
        let mut termination = File::options()
            .write(true)
            .open("/dev/termination-log")
            .map_err(|_| "cannot open workspace termination log".to_owned())?;
        let mut body = Vec::new();
        let mut receipt = Vec::new();
        write_termination(&outcome, &mut body, &mut receipt)?;
        if !body.is_empty() {
            let bytes = body
                .strip_suffix(b"\n")
                .ok_or("incomplete conflict attachment")?;
            let uid = env::var("FORGE_POD_UID")
                .map_err(|_| "missing bound Pod")?
                .parse()
                .map_err(|_| "invalid bound Pod")?;
            forge_work::worker::workspace_sync::persist_writer_attachment(
                Path::new("/run/forge-reports"),
                uid,
                bytes,
            )?;
        }
        std::io::Write::write_all(&mut termination, &receipt)
            .map_err(|_| "cannot persist writer termination receipt".into())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("forge-workspace-job: {e}");
            ExitCode::FAILURE
        }
    }
}
