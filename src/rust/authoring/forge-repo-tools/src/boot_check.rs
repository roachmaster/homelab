//! Build and run the workspace boot verification suites through Forge I/O ports.

use crate::check_test_summary::parse_and_check_test_summary;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::workspaces::{manifest_for, peers};
use forge_core::io_client::IoClient;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

forge_macros::render_template!(
    "authoring/forge-repo-tools/resources/boot-check.yaml",
    "authoring/forge-repo-tools/templates/boot-check.tmpl",
    "authoring/forge-repo-tools/resources/boot-check.schema.yaml",
);

const MEMORY_BRING_UP: &str =
    "conformance_register_freeze_create_acquire_execute_over_memory_doubles";

/// A verified startup suite and its actual test count.
#[derive(Debug, PartialEq, Eq)]
pub struct BootReceipt {
    pub package: String,
    pub target: String,
    pub passed: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Suite {
    package: String,
    target: String,
    unit: bool,
}

impl Suite {
    fn label(&self) -> String {
        format!("{} / {}", self.package, self.target)
    }
}

#[derive(Deserialize)]
#[serde(tag = "reason", rename_all = "kebab-case")]
enum CargoMessage {
    CompilerArtifact {
        manifest_path: PathBuf,
        executable: Option<PathBuf>,
        target: ArtifactTarget,
        profile: ArtifactProfile,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct ArtifactTarget {
    name: String,
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct ArtifactProfile {
    test: bool,
}

fn plan() -> Vec<Suite> {
    UNIT_PACKAGES
        .iter()
        .map(|package| Suite {
            package: (*package).into(),
            target: package.replace('-', "_"),
            unit: true,
        })
        .chain(INTEGRATION_SUITES.iter().map(|&(package, target)| Suite {
            package: package.into(),
            target: target.into(),
            unit: false,
        }))
        .collect()
}

fn list_dir_entries<F>(fs: &F, dir: &Path) -> Result<Vec<String>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::ListDir(dir.into()))? {
        RepoFsResponse::Entries(entries) => Ok(entries),
        _ => Err(RepoToolError::Io(
            "unexpected boot inventory response".into(),
        )),
    }
}

fn is_file<F>(fs: &F, path: PathBuf) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsFile(path))? {
        RepoFsResponse::Bool(flag) => Ok(flag),
        _ => Err(RepoToolError::Io("unexpected boot file response".into())),
    }
}

fn is_dir<F>(fs: &F, path: PathBuf) -> Result<bool, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    match fs.execute(RepoFsRequest::IsDir(path))? {
        RepoFsResponse::Bool(flag) => Ok(flag),
        _ => Err(RepoToolError::Io("unexpected boot dir response".into())),
    }
}

fn record_boot_crate<F>(
    fs: &F,
    crate_dir: &Path,
    package: &str,
    actual: &mut BTreeSet<String>,
) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    if is_file(fs, crate_dir.join("Cargo.toml"))?
        && is_file(fs, crate_dir.join("src/boot/mod.rs"))?
        && !actual.insert(package.to_owned())
    {
        return Err(RepoToolError::Violation(format!(
            "duplicate boot crate discovered: {package}"
        )));
    }
    Ok(())
}

fn verify_inventory<F>(fs: &F, rust_root: &Path) -> Result<(), RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
{
    let entries = list_dir_entries(fs, rust_root)?;
    let expected: BTreeSet<String> = UNIT_PACKAGES
        .iter()
        .chain(EXTERNAL_BOOT_PACKAGES)
        .map(|&pkg| pkg.to_owned())
        .collect();
    let mut actual = BTreeSet::new();
    for entry in entries {
        if entry == "target" || entry.starts_with('.') {
            continue;
        }
        let path = rust_root.join(&entry);
        if entry.starts_with("forge-") {
            record_boot_crate(fs, &path, &entry, &mut actual)?;
        } else if is_dir(fs, path.clone())? {
            for sub_entry in list_dir_entries(fs, &path)? {
                if sub_entry.starts_with("forge-") {
                    record_boot_crate(fs, &path.join(&sub_entry), &sub_entry, &mut actual)?;
                }
            }
        }
    }
    if actual != expected {
        return Err(RepoToolError::Violation(format!(
            "boot suites do not match crate boot modules. Missing suites: {:?}. Missing modules: {:?}",
            actual.difference(&expected).collect::<Vec<_>>(),
            expected.difference(&actual).collect::<Vec<_>>(),
        )));
    }
    Ok(())
}

fn build_request(manifest: &Path, suites: &[Suite]) -> RepoProcRequest {
    let mut args = vec![
        "test".into(),
        "--manifest-path".into(),
        manifest.display().to_string(),
        "--offline".into(),
        "--locked".into(),
        "--all-features".into(),
        "--lib".into(),
        "--no-run".into(),
        "--message-format=json".into(),
    ];
    let packages: BTreeSet<_> = suites.iter().map(|suite| suite.package.as_str()).collect();
    for package in packages {
        args.extend(["--package".into(), package.into()]);
    }
    let targets: BTreeSet<_> = suites
        .iter()
        .filter(|suite| !suite.unit)
        .map(|suite| suite.target.as_str())
        .collect();
    for target in targets {
        args.extend(["--test".into(), target.into()]);
    }
    RepoProcRequest::captured("cargo", args)
}

fn test_artifacts(
    output: &str,
    suites: &[Suite],
) -> Result<BTreeMap<Suite, (PathBuf, PathBuf)>, RepoToolError> {
    let mut artifacts = BTreeMap::new();
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let message = serde_json::from_str::<CargoMessage>(line).map_err(|error| {
            RepoToolError::Process(format!("read Cargo boot artifacts: {error}"))
        })?;
        let CargoMessage::CompilerArtifact {
            manifest_path,
            executable: Some(executable),
            target,
            profile: ArtifactProfile { test: true },
        } = message
        else {
            continue;
        };
        let Some(package_root) = manifest_path.parent() else {
            continue;
        };
        let Some(package) = package_root.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let is_integration = target.kind.iter().any(|kind| kind == "test");
        if let Some(suite) = suites.iter().find(|suite| {
            suite.package == package && suite.target == target.name && suite.unit != is_integration
        }) {
            if artifacts
                .insert(suite.clone(), (executable, package_root.into()))
                .is_some()
            {
                return Err(RepoToolError::Violation(format!(
                    "ambiguous boot executable for {}",
                    suite.label()
                )));
            }
        }
    }
    for suite in suites {
        if !artifacts.contains_key(suite) {
            return Err(RepoToolError::Violation(format!(
                "Cargo did not build the declared boot test {}",
                suite.label()
            )));
        }
    }
    Ok(artifacts)
}

fn test_request(suite: &Suite, executable: &Path, package_root: &Path) -> RepoProcRequest {
    let args = if suite.unit {
        vec!["boot::".into()]
    } else {
        Vec::new()
    };
    let mut request = RepoProcRequest::captured(executable.display().to_string(), args);
    request.cwd = Some(package_root.into());
    request.env_overrides = BTreeMap::from([
        ("FORGE_DISABLE_DISPOSABLE_POSTGRES".into(), "1".into()),
        ("FORGE_REQUIRE_DISPOSABLE_POSTGRES".into(), "0".into()),
    ]);
    request
}

fn record_test(suite: &Suite, response: RepoProcResponse) -> Result<BootReceipt, RepoToolError> {
    let stdout = response.stdout_str();
    if response.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "boot suite {} exited with {}\n{}\n{}",
            suite.label(),
            response.exit_code,
            stdout,
            response.stderr_str(),
        )));
    }
    let summary = parse_and_check_test_summary(&stdout, 1, 0)
        .map_err(|error| RepoToolError::Violation(format!("{}: {error}", suite.label())))?;
    if suite.unit
        && !stdout.lines().any(|line| {
            line.starts_with("test boot::") && line.ends_with(&format!("{MEMORY_BRING_UP} ... ok"))
        })
    {
        return Err(RepoToolError::Violation(format!(
            "{} did not pass the register/freeze/create/acquire/execute test",
            suite.label()
        )));
    }
    Ok(BootReceipt {
        package: suite.package.clone(),
        target: suite.target.clone(),
        passed: summary.passed,
    })
}

/// Verify every declared boot suite in one build, using local fixtures.
pub fn check_boot<F, P>(
    fs: &F,
    process: &P,
    rust_root: &Path,
) -> Result<Vec<BootReceipt>, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    verify_inventory(fs, rust_root)?;
    let suites = plan();
    let inventory = peers(fs, process, rust_root)?;
    let mut groups = BTreeMap::<PathBuf, Vec<Suite>>::new();
    for suite in &suites {
        let owner = manifest_for(inventory.as_ref(), rust_root, &suite.package)?;
        groups.entry(owner).or_default().push(suite.clone());
    }
    let mut artifacts = BTreeMap::new();
    for (manifest, group) in groups {
        let build = process.execute(build_request(&manifest, &group))?;
        if build.exit_code != 0 {
            return Err(RepoToolError::Process(format!(
                "build boot suites exited with {}\n{}",
                build.exit_code,
                build.stderr_str(),
            )));
        }
        artifacts.extend(test_artifacts(&build.stdout_str(), &group)?);
    }
    suites
        .iter()
        .map(|suite| {
            let (executable, package_root) = &artifacts[suite];
            let response = process.execute(test_request(suite, executable, package_root))?;
            record_test(suite, response)
        })
        .collect()
}

#[cfg(test)]
#[path = "boot_check_test.rs"]
mod tests;
