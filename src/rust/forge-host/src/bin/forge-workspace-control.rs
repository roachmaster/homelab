//! Trusted, per-assignment coordinator. Its only client command means "observe
//! durable state"; all authorization, writer identities and targets come from the store.
use forge_core::task::Task;
use forge_postgres::{boot::installed_workspace_proxy, PgConfig};
use forge_work_worker::workspace_sync::{Assignment, SyncScope};
use std::{
    env, fs,
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::UnixListener,
    },
    path::Path,
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};

fn run() -> Result<(), String> {
    let agent = env::var("FORGE_AGENT").map_err(|_| "missing agent")?;
    if env::var("FORGE_ROLE").as_deref() != Ok("workspace-control")
        || !matches!(agent.as_str(), "grok" | "agy" | "codex" | "muse")
    {
        return Err("invalid coordinator scope".into());
    }
    let assignment = Assignment {
        scope: SyncScope {
            owner: "mission-control".into(),
            project: "homelab".into(),
            agent: agent.clone(),
        },
        namespace: "cicd".into(),
        claim: format!("forge-{agent}-proxy-smoke-workspace"),
        branch: env::var("FORGE_AGENT_BRANCH").map_err(|_| "missing branch")?,
    };
    // A stable logical observer can resume an existing lease after replacement.
    // Every writer is a distinct immutable Job, fenced by its recorded lease and Pod UID.
    let holder = assignment.coordinator_id()?;
    let proxy = installed_workspace_proxy(
        PgConfig {
            host: "/database-socket".into(),
            user: "forge_agent".into(),
            ..PgConfig::new("mission-control")
        },
        assignment,
        holder,
    )?;
    let path = Path::new("/run/forge-coordinator/turn.sock");
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.file_type().is_socket() {
            return Err("unexpected control socket path".into());
        }
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    let listener = UnixListener::bind(path).map_err(|e| e.to_string())?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (stop, stopped) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = stop.try_send(());
    })
    .map_err(|_| "cannot install shutdown handler")?;
    loop {
        match listener.accept() {
            Ok((mut client, _)) => {
                client
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .map_err(|e| e.to_string())?;
                client
                    .set_write_timeout(Some(Duration::from_secs(1)))
                    .map_err(|e| e.to_string())?;
                let mut req = [0];
                let reply =
                    if client.read_exact(&mut req).is_ok() && req == *b"T" && proxy.run(()).is_ok()
                    {
                        b"K"
                    } else {
                        b"D"
                    };
                let _ = client.write_all(reply);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.to_string()),
        }
        if stopped.recv_timeout(Duration::from_millis(250)) != Err(mpsc::RecvTimeoutError::Timeout)
        {
            return Ok(());
        }
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("forge-workspace-control: {e}");
            ExitCode::FAILURE
        }
    }
}
