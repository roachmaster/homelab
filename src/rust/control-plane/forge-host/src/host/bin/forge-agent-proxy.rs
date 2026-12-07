//! Poll only the fixed wake endpoint on the colocated trusted coordinator.
//! The staged agent process cannot provide a revision, lease or Job result.
use forge_host::workspace_wake::{Request, SOCKET};
use std::{env, process::ExitCode, sync::mpsc, time::Duration};
fn run() -> Result<(), String> {
    let agent = env::var("FORGE_AGENT").map_err(|_| "missing agent")?;
    if env::var("FORGE_ROLE").as_deref() != Ok("agent-proxy")
        || !matches!(agent.as_str(), "grok" | "agy" | "codex" | "muse")
        || env::var("FORGE_AGENT_BRANCH").ok() != Some(format!("feature/{agent}"))
    {
        return Err("invalid workspace assignment".into());
    }
    let (stop, stopped) = mpsc::sync_channel(1);
    ctrlc::set_handler(move || {
        let _ = stop.try_send(());
    })
    .map_err(|_| "cannot install shutdown handler")?;
    let mut last = None;
    loop {
        let available = Request::Turn.send(SOCKET.as_ref()).unwrap_or(false);
        if last != Some(available) {
            eprintln!(
                "{}",
                if available {
                    "workspace coordinator accepted turn"
                } else {
                    "workspace coordinator unavailable; claims deferred"
                }
            );
            last = Some(available);
        }
        if stopped.recv_timeout(Duration::from_secs(5)) != Err(mpsc::RecvTimeoutError::Timeout) {
            return Ok(());
        }
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("forge-agent-proxy: {e}");
            ExitCode::FAILURE
        }
    }
}
