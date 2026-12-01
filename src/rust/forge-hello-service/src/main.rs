//! Thin entrypoint for `forge-hello-service`.

use forge_hello_service::{parse_args, HelloServer};
use std::process::ExitCode;
use std::sync::atomic::Ordering;

fn run() -> Result<(), String> {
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
    config.validate()?;

    let server = HelloServer::bind(config)?;
    let ready = server.ready_flag();
    let stop = server.stop_flag();
    ctrlc::set_handler(move || {
        ready.store(false, Ordering::SeqCst);
        stop.store(true, Ordering::SeqCst);
    })
    .map_err(|e| format!("install shutdown handler: {e}"))?;

    server.serve_until_shutdown()
}

fn main() -> ExitCode {
    if let Err(err) = run() {
        eprintln!("forge-hello-service: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
