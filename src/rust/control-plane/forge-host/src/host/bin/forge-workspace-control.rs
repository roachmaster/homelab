//! Trusted, per-assignment coordinator. Its only client command means "observe
//! durable state"; all authorization, writer identities and targets come from the store.
use forge_host::workspace_wake::{CoordinatorHealth, Request, SOCKET};
use forge_postgres::{boot::installed_workspace_proxy, PgConfig};
use forge_work::worker::workspace_sync::{Assignment, SyncScope};
use std::{
    env, fs,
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
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args == ["--check-writer-admission"] {
        return forge_host::workspace_supervisor::check_admission();
    }
    if args == ["--supervise"] {
        return forge_host::workspace_supervisor::run();
    }
    if args == ["--ready"] {
        return Request::Readiness
            .send(SOCKET.as_ref())
            .ok()
            .filter(|ok| *ok)
            .map(|_| ())
            .ok_or_else(|| "coordinator has no recent successful turn".to_string());
    }
    if !args.is_empty() {
        return Err("unsupported workspace coordinator operation".into());
    }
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
    let path = Path::new(SOCKET);
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.file_type().is_socket() {
            return Err("unexpected control socket path".into());
        }
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    let listener = UnixListener::bind(path).map_err(|e| e.to_string())?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o660)).map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let (subscription_stop, subscription_stopped) = mpsc::channel();
    let subscription = std::thread::spawn(move || {
        forge_host::workspace_subscription::listen(&agent, subscription_stopped)
    });
    let (stop, stopped) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = stop.try_send(());
    })
    .map_err(|_| "cannot install shutdown handler")?;
    let mut health = CoordinatorHealth::default();
    loop {
        match listener.accept() {
            Ok((client, _)) => {
                let _ = health.handle(client, &proxy);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.to_string()),
        }
        if stopped.recv_timeout(Duration::from_millis(250)) != Err(mpsc::RecvTimeoutError::Timeout)
        {
            drop(subscription_stop);
            drop(listener);
            subscription
                .join()
                .map_err(|_| "workspace subscriber panicked")?;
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
