//! Collect the branch metric from a fresh instrumented target and a distinct reporter invocation.
//! Both commands run through the verified privilege-dropping child. The parent never executes
//! candidate programs or opens a candidate-supplied summary file.
pub(super) use super::coverage_inputs as inputs;
use super::execution::BuildCommand;
use super::VerificationHost;
use crate::verifier::filesystem::digest;
use crate::verifier::{ActionRequest, ExecutionRequest, ExecutionResult};
use forge_ci_common::strict_json::strict_parse;
use forge_ci_common::workspace_coverage::{
    WorkspaceCoverage, BUILD_AND_TEST, PREBUILD_RUNNER, RAW_PROFILE, REPORT,
};
use forge_core::io_client::IoClient;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::{symlink, DirBuilderExt};
use std::path::{Component, Path, PathBuf};

pub(super) fn counts(lines: &Value) -> Result<(u64, u64), String> {
    match (lines["covered"].as_u64(), lines["count"].as_u64()) {
        (Some(hit), Some(total)) if hit <= total => Ok((hit, total)),
        _ => Err("invalid_llvm_line_counts".into()),
    }
}

/// LLVM retains the spelling of Rust path attributes. Normalize inside the
/// sealed workspace only; aliases must still refer to one tracked Rust source.
pub(super) fn measured_path<'a>(
    name: &str,
    source: &Path,
    inventory: &HashSet<&'a str>,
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
pub(super) fn inspect_summary(
    raw: &[u8],
    source: &Path,
    inventory: &[String],
) -> Result<(u64, u64), String> {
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

fn fresh<E: crate::verifier::host_env::HostEnv>(
    path: &Path,
    uid: u32,
    gid: u32,
    env: &E,
) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|_| "coverage_scratch_create_failed")?;
    env.chown(path, uid, gid, "coverage_scratch_owner_failed")
}

/// Invoke the instrumented suite, quiesce through the launcher, then ask the reporter for exact
/// counts. Only the second invocation can supply the summary that will be durably published.
pub(super) fn collect(
    request: &ActionRequest,
    layout: &crate::verifier::source::SealedSource,
    mut execute: impl FnMut(usize, &str, &[&str]) -> Result<ExecutionResult, String>,
    persist: impl FnOnce(&str, &[u8]) -> Result<(), String>,
) -> Result<WorkspaceCoverage, String> {
    run_suite(&mut execute, BUILD_AND_TEST)?;
    let raw = report_output(execute(2, "report", REPORT)?)?;
    let (covered_lines, measured_lines) = inspect_summary(&raw, &layout.source, &layout.paths)?;
    let report_sha256 = digest(&raw);
    persist(&report_sha256, &raw)?;
    measurement(
        request,
        covered_lines,
        measured_lines,
        report_sha256,
        &forge_ci_common::native_policy::native_policy_sha256(),
    )
}

fn run_suite(execute: &mut ExecuteCoverage<'_>, args: &[&str]) -> Result<(), String> {
    let compile = execute(0, "prebuild", args)?;
    if compile.interrupted || compile.code != 0 {
        return Err("coverage_precompile_failed".into());
    }
    let test = execute(1, "test", args)?;
    if test.interrupted || test.code != 0 {
        return Err("coverage_test_failed".into());
    }
    Ok(())
}

fn report_output(result: ExecutionResult) -> Result<Vec<u8>, String> {
    if result.interrupted || result.code != 0 {
        return Err("coverage_report_failed".into());
    }
    Ok(result.stdout)
}

fn measurement(
    request: &ActionRequest,
    covered_lines: u64,
    measured_lines: u64,
    report_sha256: String,
    policy: &str,
) -> Result<WorkspaceCoverage, String> {
    Ok(WorkspaceCoverage {
        action_id: request.action_id.clone(),
        candidate_commit: request.candidate_commit.clone(),
        candidate_tree: request.candidate_tree.clone(),
        required_exclusive_percent: forge_ci_common::pipeline_policy::branch_line_threshold()
            .exclusive_percent(),
        covered_lines,
        measured_lines,
        report_sha256,
        policy_manifest_sha256: forge_ci_common::native_policy::native_manifest_sha256_for_policy(
            &request.branch_scope,
            policy,
        )?,
    })
}

impl<
        P: IoClient<Request = ExecutionRequest, Response = ExecutionResult, Error = String>,
        E: crate::verifier::host_env::HostEnv,
    > VerificationHost<P, E>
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
                let p = self.config.toolchain.join("bin/cargo-llvm-cov");
                self.env.verify_installed_tool(&p)?;
                p
            }
            _ => {
                self.env.verify_installed_tool(packaged)?;
                packaged.to_path_buf()
            }
        };
        let cargo = self.config.toolchain.join("bin/cargo");
        self.env.verify_installed_tool(&cargo)?;
        let llvm = self
            .config
            .toolchain
            .join("lib/rustlib/x86_64-unknown-linux-gnu/bin");
        let cov = llvm.join("llvm-cov");
        self.env.verify_installed_tool(&cov)?;
        let profdata = llvm.join("llvm-profdata");
        self.env.verify_installed_tool(&profdata)?;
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
        let tools = Instruments {
            collector: tool,
            cargo,
            cov,
            profdata,
        };
        let persist = |hash: &str, bytes: &[u8]| {
            let destination = self
                .config
                .results_root
                .join(format!("{}.{hash}.coverage.json", request.action_id));
            crate::verifier::filesystem::atomic_bytes(
                &destination,
                bytes,
                job.fs_root_uid,
                reader_gid,
            )
        };
        if self.config.policy_sha256 == forge_ci_common::native_policy::peer_policy_sha256() {
            let manifests = forge_ci_common::release_inputs::workspace_file_map(|relative| {
                if !job.layout.paths.iter().any(|path| path == relative) {
                    return Err("untracked_coverage_manifest".into());
                }
                crate::verifier::filesystem::read_owned(
                    &job.layout.source.join(relative),
                    job.fs_root_uid,
                    16 * 1024 * 1024,
                )
            })?;
            let mut union = super::peer_coverage::LineUnion::new(job.layout, &manifests);
            for (index, name) in manifests.keys().enumerate() {
                let directory = scratch.join(name);
                fs::DirBuilder::new()
                    .mode(0o711)
                    .create(&directory)
                    .map_err(|_| "coverage_peer_scratch_failed")?;
                fs::set_permissions(
                    &directory,
                    std::os::unix::fs::PermissionsExt::from_mode(0o711),
                )
                .map_err(|_| "coverage_peer_scratch_failed")?;
                let manifest = format!("src/rust/{name}/Cargo.toml");
                let mut inputs = VerifiedInputs::default();
                let (summary, lcov) = self.with_instruments(
                    &job,
                    &directory,
                    &tools,
                    &manifest,
                    index * 4,
                    &mut inputs,
                    |run| {
                        use forge_ci_common::workspace_coverage::{
                            PEER_BUILD_AND_TEST, PEER_LINES, PEER_SUMMARY,
                        };
                        run_suite(run, PEER_BUILD_AND_TEST)?;
                        let summary = report_output(run(2, "report", PEER_SUMMARY)?)?;
                        let lcov = report_output(run(3, "lines", PEER_LINES)?)?;
                        Ok((summary, lcov))
                    },
                )?;
                let identity = inputs
                    .objects
                    .as_ref()
                    .ok_or("empty_coverage_object_inventory")?
                    .digest()?;
                let raw_profiles = inputs.raw_profiles.ok_or("no_coverage_profiles")?;
                union.add(name, identity, raw_profiles, &summary, &lcov)?;
            }
            let (covered_lines, measured_lines, raw) = union.finish(request)?;
            let report_sha256 = digest(&raw);
            persist(&report_sha256, &raw)?;
            return measurement(
                request,
                covered_lines,
                measured_lines,
                report_sha256,
                &self.config.policy_sha256,
            );
        }
        self.with_instruments(
            &job,
            &scratch,
            &tools,
            "src/rust/Cargo.toml",
            0,
            &mut VerifiedInputs::default(),
            |run| collect(request, job.layout, run, persist),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_instruments<T>(
        &self,
        job: &BuildCommand<'_>,
        scratch: &Path,
        tools: &Instruments,
        manifest: &str,
        offset: usize,
        inputs: &mut VerifiedInputs,
        measure: impl FnOnce(&mut ExecuteCoverage<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let cargo_target = scratch.join("target");
        let target = scratch.join("llvm-cov-target");
        fresh(&cargo_target, job.uid, job.gid, &self.env)?;
        fresh(&target, job.uid, job.gid, &self.env)?;
        let layout = job.layout;
        measure(&mut |phase, name, args| {
            let mut isolated = layout.clone();
            let root_name = if phase >= 2 { name } else { "compile" };
            let home = scratch.join(format!("{root_name}-home"));
            let cargo_home = scratch.join(format!("{root_name}-cargo"));
            if phase == 1 {
                inputs::retire(&home)?;
                inputs::retire(&cargo_home)?;
            }
            fresh(&home, job.uid, job.gid, &self.env)?;
            fresh(&cargo_home, job.uid, job.gid, &self.env)?;
            symlink(&self.config.cargo_registry, cargo_home.join("registry"))
                .map_err(|_| "coverage_registry_unavailable")?;
            for (key, path) in [
                ("HOME", home.as_path()),
                ("CARGO_HOME", &cargo_home),
                ("CARGO", tools.cargo.as_path()),
                ("CARGO_TARGET_DIR", &cargo_target),
                ("CARGO_LLVM_COV_TARGET_DIR", &target),
                ("LLVM_COV", tools.cov.as_path()),
                ("LLVM_PROFDATA", tools.profdata.as_path()),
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
                tools
                    .collector
                    .to_str()
                    .ok_or("invalid_coverage_path")?
                    .into(),
                "llvm-cov".into(),
            ];
            argv.extend(args.iter().map(|a| a.to_string()));
            if phase >= 2 && manifest != "src/rust/Cargo.toml" {
                let ignore = peer_ignore(
                    &layout.source.join("src/rust"),
                    &scratch.join("compile-cargo/registry/src"),
                )?;
                argv.extend(["--ignore-filename-regex".into(), ignore]);
            }
            argv.extend(["--manifest-path".into(), manifest.to_owned()]);
            let result = self.build_output(BuildCommand {
                argv,
                layout: &isolated,
                index: job.index + offset + phase,
                cancellation: job.cancellation.clone(),
                ..*job
            })?;
            if !result.interrupted && result.code == 0 {
                if phase == 0 {
                    inputs::profiles(&target, job.fs_build_uid, true)?;
                    inputs.objects = Some(inputs::ObjectInventory::capture(&target)?);
                } else {
                    if phase == 1 {
                        inputs::profiles(&target, job.fs_build_uid, false)?;
                        if manifest != "src/rust/Cargo.toml" {
                            inputs.raw_profiles = Some(inputs::raw_identity(&target)?);
                        }
                    } else if let Some(identity) = &inputs.raw_profiles {
                        if &inputs::raw_identity(&target)? != identity {
                            return Err("coverage_profile_inventory_changed".into());
                        }
                    }
                    if inputs.objects.as_ref() != Some(&inputs::ObjectInventory::capture(&target)?)
                    {
                        return Err("coverage_object_inventory_changed".into());
                    }
                }
            }
            Ok(result)
        })
    }
}

struct Instruments {
    collector: PathBuf,
    cargo: PathBuf,
    cov: PathBuf,
    profdata: PathBuf,
}

type ExecuteCoverage<'a> = dyn FnMut(usize, &str, &[&str]) -> Result<ExecutionResult, String> + 'a;

#[derive(Default)]
struct VerifiedInputs {
    objects: Option<inputs::ObjectInventory>,
    raw_profiles: Option<String>,
}

pub(super) fn peer_ignore(root: &Path, registry: &Path) -> Result<String, String> {
    fn literal(path: &Path) -> Result<String, String> {
        let mut value = String::new();
        for c in path.to_str().ok_or("invalid_coverage_path")?.chars() {
            if r"\.^$|?*+()[]{}".contains(c) {
                value.push('\\');
            }
            value.push(c);
        }
        Ok(value)
    }
    // Split before substitution: placeholder text inside an actual path must
    // never be recursively expanded.
    let (registry_prefix, source_patterns) = forge_ci_common::workspace_coverage::PEER_IGNORE
        .split_once("{compile_registry}")
        .expect("fixed filter");
    Ok(format!(
        "{}{}{}",
        registry_prefix,
        literal(registry)?,
        source_patterns.replace("{source_root}", &literal(root)?)
    ))
}
