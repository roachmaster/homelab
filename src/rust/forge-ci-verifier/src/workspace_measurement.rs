//! Collect the branch metric from a fresh instrumented target and a distinct reporter invocation.
//! Both commands run through the verified privilege-dropping child. The parent never executes
//! candidate programs or opens a candidate-supplied summary file.
#[path = "coverage_inputs.rs"]
mod inputs;
use super::execution::BuildCommand;
use super::VerificationHost;
use crate::filesystem::{digest, directory, no_symlink_components};
use crate::{ActionRequest, ExecutionRequest, ExecutionResult};
use forge_core::io_client::IoClient;
use forge_jenkins::strict_json::strict_parse;
use forge_jenkins::workspace_coverage::{
    WorkspaceCoverage, BUILD_AND_TEST, PREBUILD_RUNNER, RAW_PROFILE, REPORT,
};
use nix::unistd::{chown, Gid, Uid};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::{symlink, DirBuilderExt, MetadataExt};
use std::path::{Component, Path, PathBuf};

fn counts(lines: &Value) -> Result<(u64, u64), String> {
    match (lines["covered"].as_u64(), lines["count"].as_u64()) {
        (Some(hit), Some(total)) if hit <= total => Ok((hit, total)),
        _ => Err("invalid_llvm_line_counts".into()),
    }
}

/// LLVM retains the spelling of Rust path attributes. Normalize inside the
/// sealed workspace only; aliases must still refer to one tracked Rust source.
fn measured_path<'a>(
    name: &str,
    source: &Path,
    inventory: &'a HashSet<&'a str>,
) -> Result<&'a str, String> {
    let workspace = source.join("src/rust");
    let local = Path::new(name)
        .strip_prefix(&workspace)
        .map_err(|_| "noncandidate_coverage_file")?;
    let mut parts = PathBuf::new();
    for component in local.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::CurDir => (),
            Component::ParentDir if parts.pop() => (),
            _ => return Err("unexpected_coverage_inventory".into()),
        }
    }
    if parts.extension().and_then(|s| s.to_str()) != Some("rs") {
        return Err("unexpected_coverage_inventory".into());
    }
    let relative = Path::new("src/rust").join(parts);
    inventory
        .get(relative.to_str().ok_or("unexpected_coverage_inventory")?)
        .copied()
        .ok_or_else(|| "unexpected_coverage_inventory".into())
}
fn inspect_summary(raw: &[u8], source: &Path, inventory: &[String]) -> Result<(u64, u64), String> {
    if raw.len() > 16 * 1024 * 1024 {
        return Err("coverage_report_too_large".into());
    }
    let report = strict_parse(raw).map_err(|_| "invalid_llvm_report")?;
    let manifest = source.join("src/rust/Cargo.toml");
    if report["type"] != "llvm.coverage.json.export"
        || report["cargo_llvm_cov"]["version"] != "0.9.2"
        || report["cargo_llvm_cov"]["manifest_path"].as_str() != manifest.to_str()
    {
        return Err("wrong_workspace_report".into());
    }
    let [data] = report["data"]
        .as_array()
        .ok_or("missing_coverage_data")?
        .as_slice()
    else {
        return Err("ambiguous_coverage_data".into());
    };
    let files = data["files"].as_array().ok_or("missing_coverage_files")?;
    let inventory: HashSet<_> = inventory.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    let mut hit = 0u64;
    let mut total = 0u64;
    for file in files {
        let name = file["filename"]
            .as_str()
            .ok_or("missing_coverage_filename")?;
        let relative = measured_path(name, source, &inventory)?;
        if !seen.insert(relative) {
            return Err("unexpected_coverage_inventory".into());
        }
        let (file_hit, measured) = counts(&file["summary"]["lines"])?;
        hit = hit.checked_add(file_hit).ok_or("coverage_count_overflow")?;
        total = total
            .checked_add(measured)
            .ok_or("coverage_count_overflow")?;
    }
    if total == 0 || counts(&data["totals"]["lines"])? != (hit, total) {
        return Err("coverage_totals_disagree".into());
    }
    Ok((hit, total))
}

fn fresh(path: &Path, uid: u32, gid: u32) -> Result<(), String> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|_| "coverage_scratch_create_failed")?;
    chown(path, Some(Uid::from_raw(uid)), Some(Gid::from_raw(gid)))
        .map_err(|_| "coverage_scratch_owner_failed".into())
}

/// The configured CI toolchain is a protected mount. Refuse a user-writable path
/// even when its executable happens to report the expected version.
fn installed(path: &Path) -> Result<PathBuf, String> {
    no_symlink_components(path)?;
    for ancestor in path.ancestors().skip(1) {
        directory(ancestor, 0)?;
    }
    let m = fs::symlink_metadata(path).map_err(|_| "coverage_tool_unavailable")?;
    if !m.is_file() || m.uid() != 0 || m.mode() & 0o022 != 0 || m.mode() & 0o111 == 0 {
        return Err("untrusted_coverage_tool".into());
    }
    Ok(path.to_owned())
}

/// Invoke the instrumented suite, quiesce through the launcher, then ask the reporter for exact
/// counts. Only the second invocation can supply the summary that will be durably published.
fn collect(
    request: &ActionRequest,
    layout: &crate::source::SealedSource,
    mut execute: impl FnMut(usize, &str, &[&str]) -> Result<ExecutionResult, String>,
    persist: impl FnOnce(&str, &[u8]) -> Result<(), String>,
) -> Result<WorkspaceCoverage, String> {
    let compile = execute(0, "prebuild", BUILD_AND_TEST)?;
    if compile.interrupted || compile.code != 0 {
        return Err("coverage_precompile_failed".into());
    }
    let test = execute(1, "test", BUILD_AND_TEST)?;
    if test.interrupted || test.code != 0 {
        return Err("coverage_test_failed".into());
    }
    let report = execute(2, "report", REPORT)?;
    if report.interrupted || report.code != 0 {
        return Err("coverage_report_failed".into());
    }
    let (covered_lines, measured_lines) =
        inspect_summary(&report.stdout, &layout.source, &layout.paths)?;
    let report_sha256 = digest(&report.stdout);
    persist(&report_sha256, &report.stdout)?;
    Ok(WorkspaceCoverage {
        action_id: request.action_id.clone(),
        candidate_commit: request.candidate_commit.clone(),
        candidate_tree: request.candidate_tree.clone(),
        required_exclusive_percent: forge_jenkins::pipeline_policy::branch_line_threshold()
            .exclusive_percent(),
        covered_lines,
        measured_lines,
        report_sha256,
        policy_manifest_sha256: forge_jenkins::native_policy::native_manifest_sha256(
            &request.branch_scope,
        )?,
    })
}

impl<P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String>>
    VerificationHost<P>
{
    pub(super) fn measure_workspace(
        &self,
        request: &ActionRequest,
        reader_gid: u32,
        job: BuildCommand<'_>,
    ) -> Result<WorkspaceCoverage, String> {
        let packaged = Path::new("/usr/local/libexec/forge-ci-tools/cargo-llvm-cov");
        let tool = match fs::symlink_metadata(packaged) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                installed(&self.config.toolchain.join("bin/cargo-llvm-cov"))?
            }
            _ => installed(packaged)?,
        };
        let cargo = installed(&self.config.toolchain.join("bin/cargo"))?;
        let llvm = self
            .config
            .toolchain
            .join("lib/rustlib/x86_64-unknown-linux-gnu/bin");
        let cov = installed(&llvm.join("llvm-cov"))?;
        let profdata = installed(&llvm.join("llvm-profdata"))?;
        let scratch = job.active.join("workspace-coverage");
        fs::DirBuilder::new()
            .mode(0o711)
            .create(&scratch)
            .map_err(|_| "coverage_root_create_failed")?;
        fs::set_permissions(
            &scratch,
            std::os::unix::fs::PermissionsExt::from_mode(0o711),
        )
        .map_err(|_| "coverage_root_permissions_failed")?;
        let cargo_target = scratch.join("target");
        // The official branch profile keeps Cargo-spawned fixtures (including
        // trybuild) outside the directory used for the instrumented test objects.
        let target = scratch.join("llvm-cov-target");
        fresh(&cargo_target, job.uid, job.gid)?;
        fresh(&target, job.uid, job.gid)?;
        let layout = job.layout;
        let mut expected_objects = None;
        collect(
            request,
            layout,
            |phase, name, args| {
                let mut isolated = layout.clone();
                let root_name = if phase == 2 { name } else { "compile" };
                let home = scratch.join(format!("{root_name}-home"));
                let cargo_home = scratch.join(format!("{root_name}-cargo"));
                if phase == 1 {
                    inputs::retire(&home)?;
                    inputs::retire(&cargo_home)?;
                }
                fresh(&home, job.uid, job.gid)?;
                fresh(&cargo_home, job.uid, job.gid)?;
                symlink(&self.config.cargo_registry, cargo_home.join("registry"))
                    .map_err(|_| "coverage_registry_unavailable")?;
                for (key, path) in [
                    ("HOME", &home),
                    ("CARGO_HOME", &cargo_home),
                    ("CARGO", &cargo),
                    ("CARGO_TARGET_DIR", &cargo_target),
                    ("CARGO_LLVM_COV_TARGET_DIR", &target),
                    ("LLVM_COV", &cov),
                    ("LLVM_PROFDATA", &profdata),
                ] {
                    isolated.environment.insert(
                        key.into(),
                        path.to_str().ok_or("invalid_coverage_path")?.into(),
                    );
                }
                isolated.environment.remove("CARGO_PROFILE_DEV_DEBUG");
                isolated
                    .environment
                    .insert("FORGE_DISABLE_DISPOSABLE_POSTGRES".into(), "1".into());
                isolated
                    .environment
                    .insert("LLVM_PROFILE_FILE_NAME".into(), RAW_PROFILE.into());
                if phase == 0 {
                    isolated.environment.insert(
                        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER".into(),
                        PREBUILD_RUNNER.into(),
                    );
                }
                let mut argv = vec![
                    tool.to_str().ok_or("invalid_coverage_path")?.into(),
                    "llvm-cov".into(),
                ];
                argv.extend(args.iter().map(|a| a.to_string()));
                argv.extend(["--manifest-path".into(), "src/rust/Cargo.toml".into()]);
                let result = self.build_output(BuildCommand {
                    argv,
                    layout: &isolated,
                    index: job.index + phase,
                    cancellation: job.cancellation.clone(),
                    ..job
                })?;
                if !result.interrupted && result.code == 0 {
                    if phase == 0 {
                        inputs::profiles(&target, job.uid, true)?;
                        expected_objects = Some(inputs::ObjectInventory::capture(&target)?);
                    } else {
                        if phase == 1 {
                            inputs::profiles(&target, job.uid, false)?;
                        }
                        if expected_objects.as_ref()
                            != Some(&inputs::ObjectInventory::capture(&target)?)
                        {
                            return Err("coverage_object_inventory_changed".into());
                        }
                    }
                }
                Ok(result)
            },
            |hash, bytes| {
                let destination = self
                    .config
                    .results_root
                    .join(format!("{}.{hash}.coverage.json", request.action_id));
                crate::filesystem::atomic_bytes(&destination, bytes, 0, reader_gid)
            },
        )
    }
}

#[cfg(test)]
#[path = "workspace_measurement_tests.rs"]
mod tests;
