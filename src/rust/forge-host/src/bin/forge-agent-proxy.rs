//! Poll only the fixed wake endpoint on the colocated trusted coordinator.
//! The staged agent process cannot provide a revision, lease or Job result.
use std::{
    env,
    io::{Read, Write},
    os::unix::net::UnixStream,
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};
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
        let wake = || -> std::io::Result<bool> {
            let mut socket = UnixStream::connect("/run/forge-coordinator/turn.sock")?;
            socket.set_read_timeout(Some(Duration::from_secs(45)))?;
            socket.set_write_timeout(Some(Duration::from_secs(1)))?;
            socket.write_all(b"T")?;
            let mut reply = [0];
            socket.read_exact(&mut reply)?;
            Ok(reply == *b"K")
        };
        let available = wake().unwrap_or(false);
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
