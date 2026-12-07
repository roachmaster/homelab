//! Thin entrypoint for `forge-hello-service`.

use forge_host::hello_service::boot;
use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(err) = boot::run() {
        eprintln!("forge-hello-service: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
