//! CLI parser and execution adapter for `forge-repo reap-cargo-targets`.

use super::CliError;
use forge_core::io_client::IoClient;
use forge_repo_tools::{
    ReapMode, RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse, RepoToolError,
    RepoToolsService, TargetReapConfig, TargetReapReport,
};
use std::path::PathBuf;

pub(super) const REAP_USAGE: &str = "usage: forge-repo reap-cargo-targets [--scan-root <PATH>]... [--canonical-target <PATH>] [--max-bytes <BYTES>] [--low-water-bytes <BYTES>] [--active-grace-secs <SECS>] [--test-bin-ttl-secs <SECS>] [--incremental-ttl-secs <SECS>] [--max-age-secs <SECS>] [--keep-peer-targets] [--dry-run | --enforce] [--format json|text]";

fn parse_u64_flag(flag: &str, raw: Option<&String>) -> Result<u64, CliError> {
    let Some(val) = raw else {
        return Err(CliError::Usage(format!(
            "{flag} requires an unsigned integer\n{REAP_USAGE}"
        )));
    };
    val.parse::<u64>().map_err(|e| {
        CliError::Usage(format!(
            "{flag} expects an unsigned integer, got {val:?}: {e}\n{REAP_USAGE}"
        ))
    })
}

fn parse_path_flag(flag: &str, raw: Option<&String>) -> Result<PathBuf, CliError> {
    let Some(val) = raw else {
        return Err(CliError::Usage(format!(
            "{flag} requires a path\n{REAP_USAGE}"
        )));
    };
    if val.is_empty() || val.starts_with('-') {
        return Err(CliError::Usage(format!(
            "{flag} expects an explicit path, got {val:?}\n{REAP_USAGE}"
        )));
    }
    Ok(PathBuf::from(val))
}

fn format_gib(bytes: u64) -> String {
    let gib = (bytes as f64) / (1024.0 * 1024.0 * 1024.0);
    format!("{gib:.2} GiB ({bytes} B)")
}

fn render_text_report(report: &TargetReapReport) -> String {
    let mode = match report.mode {
        ReapMode::DryRun => "dry-run",
        ReapMode::Enforce => "enforce",
    };
    let mut lines = vec![format!(
        "Cargo target reaper [{mode}]: discovered={} reaped={} skipped={} files_removed={} dirs_removed={} within_ceiling={}",
        report.targets_discovered,
        report.targets_reaped,
        report.skipped.len(),
        report.files_removed,
        report.dirs_removed,
        report.within_ceiling
    )];
    lines.push(format!(
        "  bytes_before={}  reclaimed={}  bytes_after={}  ceiling={}  low_water={}",
        format_gib(report.bytes_before),
        format_gib(report.bytes_reclaimed),
        format_gib(report.bytes_after),
        format_gib(report.max_total_bytes),
        format_gib(report.low_water_bytes),
    ));
    for skipped in &report.skipped {
        lines.push(format!(
            "  skip [{:?}] {}",
            skipped.reason,
            skipped.path.display()
        ));
    }
    for action in &report.actions {
        let kind = if action.is_dir { "dir" } else { "file" };
        lines.push(format!(
            "  reap [{:?}] ({kind}, {} B) {}",
            action.tier,
            action.reclaimed_bytes,
            action.path.display()
        ));
    }
    lines.join("\n")
}

pub(super) fn run_reap_cargo_targets_subcmd<F, P>(
    svc: &RepoToolsService<F, P>,
    rest: &[String],
) -> Result<i32, CliError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut cfg = TargetReapConfig::default();
    let mut explicit_canonical: Option<PathBuf> = None;
    let mut explicit_mode: Option<ReapMode> = None;
    let mut format = "text".to_string();
    let mut i = 0;

    while i < rest.len() {
        match rest[i].as_str() {
            "-h" | "--help" => {
                println!("{REAP_USAGE}");
                return Ok(0);
            }
            "--scan-root" => {
                let p = parse_path_flag("--scan-root", rest.get(i + 1))?;
                cfg.scan_roots.push(p);
                i += 2;
            }
            "--canonical-target" => {
                let p = parse_path_flag("--canonical-target", rest.get(i + 1))?;
                explicit_canonical = Some(p);
                i += 2;
            }
            "--max-bytes" => {
                cfg.max_total_bytes = parse_u64_flag("--max-bytes", rest.get(i + 1))?;
                i += 2;
            }
            "--low-water-bytes" => {
                cfg.low_water_bytes = parse_u64_flag("--low-water-bytes", rest.get(i + 1))?;
                i += 2;
            }
            "--active-grace-secs" => {
                cfg.active_grace_secs = parse_u64_flag("--active-grace-secs", rest.get(i + 1))?;
                i += 2;
            }
            "--test-bin-ttl-secs" => {
                cfg.test_bin_ttl_secs = parse_u64_flag("--test-bin-ttl-secs", rest.get(i + 1))?;
                i += 2;
            }
            "--incremental-ttl-secs" => {
                cfg.incremental_ttl_secs =
                    parse_u64_flag("--incremental-ttl-secs", rest.get(i + 1))?;
                i += 2;
            }
            "--max-age-secs" => {
                cfg.max_age_secs = parse_u64_flag("--max-age-secs", rest.get(i + 1))?;
                i += 2;
            }
            "--keep-peer-targets" => {
                cfg.reap_redundant_targets = false;
                i += 1;
            }
            "--dry-run" => {
                if explicit_mode == Some(ReapMode::Enforce) {
                    return Err(CliError::Usage(format!(
                        "pass either --dry-run or --enforce, not both\n{REAP_USAGE}"
                    )));
                }
                explicit_mode = Some(ReapMode::DryRun);
                i += 1;
            }
            "--enforce" => {
                if explicit_mode == Some(ReapMode::DryRun) {
                    return Err(CliError::Usage(format!(
                        "pass either --dry-run or --enforce, not both\n{REAP_USAGE}"
                    )));
                }
                explicit_mode = Some(ReapMode::Enforce);
                i += 1;
            }
            "--format" => {
                let Some(val) = rest.get(i + 1) else {
                    return Err(CliError::Usage(format!(
                        "--format requires json or text\n{REAP_USAGE}"
                    )));
                };
                if !matches!(val.as_str(), "json" | "text") {
                    return Err(CliError::Usage(format!(
                        "--format must be json or text, got {val:?}\n{REAP_USAGE}"
                    )));
                }
                format = val.clone();
                i += 2;
            }
            other => {
                return Err(CliError::Usage(format!(
                    "unexpected argument {other:?}\n{REAP_USAGE}"
                )));
            }
        }
    }

    if cfg.scan_roots.is_empty() {
        cfg.scan_roots.push(svc.rust_root().to_path_buf());
        if explicit_canonical.is_none() {
            explicit_canonical = Some(svc.rust_root().join("target"));
        }
    }
    cfg.canonical_target = explicit_canonical;
    cfg.mode = explicit_mode.unwrap_or(ReapMode::DryRun);

    let report = svc
        .reap_cargo_targets(&cfg)
        .map_err(|e| CliError::Runtime(e.to_string()))?;

    if format == "json" {
        let rendered = serde_json::to_string_pretty(&report)
            .map_err(|e| CliError::Runtime(e.to_string()))?;
        println!("{rendered}");
    } else {
        println!("{}", render_text_report(&report));
    }

    Ok(0)
}
