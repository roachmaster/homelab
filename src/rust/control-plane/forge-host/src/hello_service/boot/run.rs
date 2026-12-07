//! Process entry: environment overlay, shutdown handler, and serve loop.

use super::assemble;
use crate::hello_service::parse_args;
use std::sync::atomic::Ordering;

/// Load CLI and environment configuration, then serve until shutdown.
pub fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config = parse_args(&args)?;
    if let Ok(addr) = std::env::var("FORGE_BIND_ADDR") {
        config.bind_addr = addr
            .parse()
            .map_err(|e| format!("invalid FORGE_BIND_ADDR `{addr}`: {e}"))?;
    }
    if let Ok(name) = std::env::var("FORGE_SERVICE_NAME") {
        config.service_name = name;
    }
    if let Ok(release_id) = std::env::var("FORGE_RELEASE_ID") {
        config.release_id = release_id;
    }
    let server = assemble(config)?;
    let ready = server.ready_flag();
    let stop = server.stop_flag();
    ctrlc::set_handler(move || {
        ready.store(false, Ordering::SeqCst);
        stop.store(true, Ordering::SeqCst);
    })
    .map_err(|e| format!("install shutdown handler: {e}"))?;

    server.serve_until_shutdown()
}
