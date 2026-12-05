//! Init-container entry point. The shared base and mounts establish the trust roots.
use forge_k8s::agent_bundle::{bootstrap_pod, Mounts};
use std::process::ExitCode;

fn start() -> Result<(), String> {
    let agent = std::env::var("FORGE_AGENT").map_err(|_| "missing FORGE_AGENT")?;
    let branch = std::env::var("FORGE_AGENT_BRANCH").map_err(|_| "missing FORGE_AGENT_BRANCH")?;
    let selected = bootstrap_pod(
        &agent,
        &branch,
        Mounts {
            distribution: "/distribution".as_ref(),
            binaries: "/workspace/binaries".as_ref(),
            selection: "/run/forge-version".as_ref(),
        },
        &mut std::io::stderr().lock(),
    )?;
    println!("active proxy version {}", selected.version);
    Ok(())
}
fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
