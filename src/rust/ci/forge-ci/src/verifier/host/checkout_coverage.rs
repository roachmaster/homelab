//! Diagnostic peer coverage for an agent's read-only checkout. Protected receipts use the
//! privilege-separated verification host. Both consumers validate and union the same line exports.
use super::coverage_inputs::{raw_identity, ObjectInventory};
use super::peer_coverage::LineUnion;
use super::workspace_measurement::peer_ignore;
use forge_ci_common::release_inputs::{workspace_file_map, PEER_WORKSPACES};
use forge_ci_common::workspace_coverage::{
    PEER_BUILD_AND_TEST, PEER_LINES, PEER_SUMMARY, RAW_PROFILE,
};
use forge_clients::process::{
    Config, EnvPolicy, ProcessOps, ProcessService, StdioPolicy, SystemProcessClient, TimeoutPolicy,
};
use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::io::BufWriter;
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn git(process: &dyn ProcessOps, args: &[&str]) -> Result<Vec<u8>> {
    let response = process
        .call("git")
        .arg("--no-optional-locks")
        .args(args.iter().copied())
        .stdio(StdioPolicy::Capture {
            max_stdout: Some(32 * 1024 * 1024),
            max_stderr: Some(65536),
            discard_stderr: false,
        })
        .execute()?;
    if !response.status.success() || response.stdout_truncated {
        return Err(format!(
            "git {args:?}: {} {}",
            response.status,
            String::from_utf8_lossy(&response.stderr)
        )
        .into());
    }
    Ok(response.stdout)
}

fn revision(process: &dyn ProcessOps) -> Result<String> {
    git(process, &["diff", "--quiet", "HEAD"])?;
    Ok(
        String::from_utf8(git(process, &["rev-parse", "--verify", "HEAD"])?)?
            .trim()
            .to_string(),
    )
}

/// Collect from the repository root into a new directory. A partial run never writes summary.json.
pub fn measure_checkout_coverage(output: &Path, expected: Option<&str>) -> Result<()> {
    let process = ProcessService::from_io(SystemProcessClient::new(Config::allow_unbounded()));
    let source = std::env::current_dir()?.canonicalize()?;
    if !git(&process, &["rev-parse", "--show-prefix"])?
        .trim_ascii()
        .is_empty()
    {
        return Err("run checkout coverage at the repository root".into());
    }
    let commit = revision(&process)?;
    if expected.is_some_and(|r| r != commit) {
        return Err("checkout does not match selected source revision".into());
    }
    let inventory = git(&process, &["ls-files", "-z", "--", "src/rust"])?;
    let paths: Vec<_> = std::str::from_utf8(&inventory)?
        .split_terminator('\0')
        .map(str::to_owned)
        .collect();
    let manifests =
        workspace_file_map(|path| fs::read(source.join(path)).map_err(|e| format!("{path}: {e}")))?;
    let mut union = LineUnion::from_checkout(&source, &paths, &manifests);
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cargo")))
        .ok_or("Cargo registry location unavailable")?;
    let ignore = peer_ignore(
        &source.join("src/rust"),
        &std::path::absolute(cargo_home)?.join("registry/src"),
    )?;
    fs::create_dir(output)?;
    let output = output.canonicalize()?;
    for name in PEER_WORKSPACES {
        eprintln!("Collecting {name} workspace");
        let peer = output.join(name);
        fs::create_dir(&peer)?;
        let target = peer.join("llvm-target");
        let environment: BTreeMap<_, _> = [
            (
                "CARGO_LLVM_COV_TARGET_DIR",
                target.to_str().ok_or("non-UTF-8 target path")?,
            ),
            (
                "CARGO_TARGET_DIR",
                peer.join("cargo-target")
                    .to_str()
                    .ok_or("non-UTF-8 target path")?,
            ),
            (
                "FORGE_PUBLIC_CONSUMER_TARGET_DIR",
                peer.join("consumer-target")
                    .to_str()
                    .ok_or("non-UTF-8 target path")?,
            ),
            ("FORGE_DISABLE_DISPOSABLE_POSTGRES", "1"),
            ("LLVM_PROFILE_FILE_NAME", RAW_PROFILE),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let manifest = format!("src/rust/{name}/Cargo.toml");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let run = |args: &[&str], output_file: Option<&Path>| -> Result<()> {
            let mut command = process
                .call(&cargo)
                .arg("llvm-cov")
                .args(args.iter().copied())
                .arg("--manifest-path")
                .arg(&manifest);
            if let Some(file) = output_file {
                command = command
                    .arg("--ignore-filename-regex")
                    .arg(&ignore)
                    .arg("--output-path")
                    .arg(file.to_str().ok_or("non-UTF-8 output path")?);
            } else {
                command = command.arg("--no-fail-fast");
            }
            let response = command
                .env(EnvPolicy::InheritWith(environment.clone()))
                .stdio(StdioPolicy::Inherit)
                .timeout(TimeoutPolicy::Unbounded)
                .execute()?;
            if !response.status.success() {
                return Err(format!("{name} cargo llvm-cov {args:?}: {}", response.status).into());
            }
            Ok(())
        };
        run(PEER_BUILD_AND_TEST, None)?;
        let objects = ObjectInventory::capture(&target)?;
        let profiles = raw_identity(&target)?;
        let summary = peer.join("summary.json");
        let lines = peer.join("lines.lcov");
        for (args, file) in [(PEER_SUMMARY, &summary), (PEER_LINES, &lines)] {
            run(args, Some(file))?;
            if ObjectInventory::capture(&target)? != objects || raw_identity(&target)? != profiles {
                return Err(format!("coverage inputs changed during export for {name}").into());
            }
        }
        union.add(
            name,
            objects.digest()?,
            profiles,
            &fs::read(summary)?,
            &fs::read(lines)?,
        )?;
        // These are temporary build trees inside this run's freshly created evidence directory.
        for dir in [
            target,
            peer.join("cargo-target"),
            peer.join("consumer-target"),
        ] {
            if dir.exists() {
                fs::remove_dir_all(dir)?;
            }
        }
    }
    if revision(&process)? != commit {
        return Err("checkout changed during coverage collection".into());
    }
    union.write_lcov(BufWriter::new(fs::File::create(output.join("lines.lcov"))?))?;
    let (covered, measured, mut evidence) = union.evidence()?;
    evidence["source_commit"] = commit.as_str().into();
    evidence["collector"] = "checkout".into();
    fs::write(output.join("evidence.json"), serde_json::to_vec(&evidence)?)?;
    let summary = serde_json::json!({"source_commit":commit,"workspaces":PEER_WORKSPACES,
        "metric":evidence["metric"],"covered_lines":covered,"measured_lines":measured,
        "evidence":"evidence.json","lcov":"lines.lcov"});
    let tmp = output.join("summary.partial");
    fs::write(&tmp, serde_json::to_vec(&summary)?)?;
    fs::rename(tmp, output.join("summary.json"))?;
    println!("{covered}/{measured} distinct tracked executable lines covered");
    Ok(())
}
