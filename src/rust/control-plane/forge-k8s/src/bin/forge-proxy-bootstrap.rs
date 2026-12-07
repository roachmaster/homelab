//! Init-container entry point. The shared base and mounts establish the trust roots.
use forge_k8s::agent_bundle::{bootstrap_pod, bootstrap_writer, Mounts};
use std::process::ExitCode;

fn start() -> Result<(), String> {
    let agent = std::env::var("FORGE_AGENT").map_err(|_| "missing FORGE_AGENT")?;
    let branch = std::env::var("FORGE_AGENT_BRANCH").map_err(|_| "missing FORGE_AGENT_BRANCH")?;
    let mounts = Mounts {
        distribution: "/distribution".as_ref(),
        binaries: "/workspace/binaries".as_ref(),
        selection: "/run/forge-version".as_ref(),
    };
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let version = if args.is_empty() {
        bootstrap_pod(&agent, &branch, mounts, &mut std::io::stderr().lock())?.version
    } else if args == ["--writer"] {
        bootstrap_writer(&agent, &branch, mounts)?
    } else {
        return Err("unknown proxy bootstrap command".into());
    };
    println!("active binary version {version}");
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
