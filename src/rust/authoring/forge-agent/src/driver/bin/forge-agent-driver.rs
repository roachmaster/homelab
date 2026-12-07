//! Entry point for the Unix fixture benchmark.

#[cfg(unix)]
mod unix;

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    unix::run()
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("forge-agent-driver requires Unix");
    std::process::ExitCode::FAILURE
}
