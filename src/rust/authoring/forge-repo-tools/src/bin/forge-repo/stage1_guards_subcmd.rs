//! CLI subcommands for Stage-1 reachability, credential parity, and
//! requirement/comprehension contract validators.

use super::{parse_root_args, CliError, RootParse};
use forge_repo_tools::{RepoToolsService, SystemRepoFs, SystemRepoProcess};
use std::path::PathBuf;

pub(super) const CHECK_REACHABILITY_USAGE: &str =
    "usage: forge-repo check-reachability [--root <PATH> | <PATH>] [--format json|text]";
pub(super) const CHECK_CREDENTIAL_PARITY_USAGE: &str =
    "usage: forge-repo check-credential-parity [--root <PATH> | <PATH>] [--format json|text]";
pub(super) const VALIDATE_REQUIREMENT_USAGE: &str =
    "usage: forge-repo validate-requirement <PATH> [--format json|text]";
pub(super) const VALIDATE_COMPREHENSION_USAGE: &str =
    "usage: forge-repo validate-comprehension <PATH> [--contract <PATH>] [--format json|text]";

pub(super) fn run_check_reachability(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    rest: &[String],
) -> Result<i32, CliError> {
    let (root, format) = match parse_root_args(rest, CHECK_REACHABILITY_USAGE, true, false)? {
        RootParse::Help => {
            println!("{CHECK_REACHABILITY_USAGE}");
            return Ok(0);
        }
        RootParse::Parsed { root, format, .. } => (root, format),
    };
    let report = svc
        .check_reachability(root.as_deref())
        .map_err(|e| CliError::Runtime(e.to_string()))?;
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| CliError::Runtime(e.to_string()))?
        );
    } else {
        for f in &report.findings {
            eprintln!(
                "ERROR [{}] {} ({}): {}",
                f.code, f.subject, f.source, f.message
            );
        }
        println!(
            "Reachability guard: {} error(s) ({} files scanned, {} production binaries, {} reachable files, {} destinations, {} consumers, {} registrars, {} deferred)",
            report.findings.len(),
            report.files_scanned,
            report.production_binaries,
            report.reachable_files,
            report.destinations_checked,
            report.consumers_checked,
            report.registrars_checked,
            report.deferred_consumers + report.deferred_registrars,
        );
    }
    Ok(if report.is_ok() { 0 } else { 1 })
}

pub(super) fn run_check_credential_parity(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    rest: &[String],
) -> Result<i32, CliError> {
    let (root, format) = match parse_root_args(rest, CHECK_CREDENTIAL_PARITY_USAGE, true, false)? {
        RootParse::Help => {
            println!("{CHECK_CREDENTIAL_PARITY_USAGE}");
            return Ok(0);
        }
        RootParse::Parsed { root, format, .. } => (root, format),
    };
    let report = svc
        .check_credential_parity(root.as_deref())
        .map_err(|e| CliError::Runtime(e.to_string()))?;
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| CliError::Runtime(e.to_string()))?
        );
    } else {
        for f in &report.findings {
            eprintln!(
                "ERROR [{}] {} ({}): {}",
                f.code, f.unit, f.credential, f.message
            );
        }
        println!(
            "Credential parity guard: {} error(s) ({} Rust files scanned, {} systemd units scanned, {} Forge service units checked)",
            report.findings.len(),
            report.rust_files_scanned,
            report.units_scanned,
            report.units.len(),
        );
    }
    Ok(if report.is_ok() { 0 } else { 1 })
}

pub(super) fn run_validate_requirement(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    rest: &[String],
) -> Result<i32, CliError> {
    let (path, format, _) = parse_validator_args(rest, VALIDATE_REQUIREMENT_USAGE, false)?;
    let report = svc
        .validate_requirement_contract(&path)
        .map_err(|e| CliError::Runtime(e.to_string()))?;
    print_validation_report(&report, &format, &path)
}

pub(super) fn run_validate_comprehension(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    rest: &[String],
) -> Result<i32, CliError> {
    let (path, format, contract) = parse_validator_args(rest, VALIDATE_COMPREHENSION_USAGE, true)?;
    let report = svc
        .validate_comprehension_manifest(&path, contract.as_deref())
        .map_err(|e| CliError::Runtime(e.to_string()))?;
    print_validation_report(&report, &format, &path)
}

fn parse_validator_args(
    rest: &[String],
    usage_str: &str,
    allow_contract: bool,
) -> Result<(PathBuf, String, Option<PathBuf>), CliError> {
    let mut path: Option<PathBuf> = None;
    let mut contract: Option<PathBuf> = None;
    let mut format = "text".to_string();
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--format" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(CliError::Usage(format!(
                        "--format requires a value\n{usage_str}"
                    )));
                };
                if !matches!(val.as_str(), "json" | "text") {
                    return Err(CliError::Usage(format!(
                        "--format must be json or text, got {val:?}\n{usage_str}"
                    )));
                }
                format = val.clone();
                i += 2;
            }
            "--contract" if allow_contract => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(CliError::Usage(format!(
                        "--contract requires a path\n{usage_str}"
                    )));
                };
                if val.starts_with('-') {
                    return Err(CliError::Usage(format!(
                        "--contract expects a path, got flag {val:?}\n{usage_str}"
                    )));
                }
                contract = Some(PathBuf::from(val));
                i += 2;
            }
            arg if arg.starts_with('-') => {
                return Err(CliError::Usage(format!(
                    "unexpected flag {arg:?}\n{usage_str}"
                )));
            }
            arg => {
                if path.is_some() {
                    return Err(CliError::Usage(format!(
                        "unexpected extra positional argument {arg:?}\n{usage_str}"
                    )));
                }
                path = Some(PathBuf::from(arg));
                i += 1;
            }
        }
    }
    let path = path.ok_or_else(|| CliError::Usage(usage_str.to_string()))?;
    Ok((path, format, contract))
}

fn print_validation_report(
    report: &forge_repo_tools::ContractValidationReport,
    format: &str,
    path: &std::path::Path,
) -> Result<i32, CliError> {
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(report).map_err(|e| CliError::Runtime(e.to_string()))?
        );
    } else if report.is_ok() {
        println!("VALID ({:?}): {}", report.kind, path.display());
    } else {
        for err in &report.errors {
            eprintln!("ERROR [{}] {}: {}", err.code, err.field, err.message);
        }
        eprintln!(
            "INVALID ({:?}): {} ({} error(s))",
            report.kind,
            path.display(),
            report.errors.len()
        );
    }
    Ok(if report.is_ok() { 0 } else { 1 })
}
