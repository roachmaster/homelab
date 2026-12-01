use forge_repo_tools::{
    DeployChecklistInput, PreCiGateInput, PreCiGateVerdict, ReleaseMode, RepoToolsService,
    ReviewSizeBudget, SystemRepoFs, SystemRepoProcess, TakeoverRequest,
    DEFAULT_REVIEW_MAX_CHANGED_LINES, DEFAULT_REVIEW_MAX_FILES,
};
use std::fs;
use std::path::PathBuf;

pub(super) fn run_delivery_subcmd(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    subcmd: &str,
    rest: &[String],
) -> Result<Option<i32>, String> {
    match subcmd {
        "pre-ci-gate" => run_pre_ci_gate_subcmd(svc, rest).map(Some),
        "release-procedure" => run_release_procedure_subcmd(svc, rest).map(Some),
        "record-takeover" => run_record_takeover_subcmd(svc, rest).map(Some),
        _ => Ok(None),
    }
}

fn run_record_takeover_subcmd(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    rest: &[String],
) -> Result<i32, String> {
    let mut checkpoint: Option<PathBuf> = None;
    let mut request: Option<PathBuf> = None;
    let mut format = "text".to_string();

    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--checkpoint" if i + 1 < rest.len() => {
                checkpoint = Some(PathBuf::from(&rest[i + 1]));
                i += 2;
            }
            "--request" if i + 1 < rest.len() => {
                request = Some(PathBuf::from(&rest[i + 1]));
                i += 2;
            }
            "--format" if i + 1 < rest.len() => {
                let val = rest[i + 1].as_str();
                if !matches!(val, "json" | "text") {
                    return Err(format!("--format must be json or text, got {val:?}"));
                }
                format = val.to_string();
                i += 2;
            }
            other => {
                return Err(format!(
                    "record-takeover: unexpected argument {other:?}\nusage: forge-repo record-takeover --checkpoint <path> --request <path.json> [--format json|text]"
                ));
            }
        }
    }

    let checkpoint_path =
        checkpoint.ok_or_else(|| "record-takeover requires --checkpoint <path>".to_string())?;
    let request_path =
        request.ok_or_else(|| "record-takeover requires --request <path.json>".to_string())?;
    let raw = fs::read_to_string(&request_path).map_err(|e| {
        format!(
            "failed to read takeover request {}: {e}",
            request_path.display()
        )
    })?;
    let req: TakeoverRequest = serde_json::from_str(&raw).map_err(|e| {
        format!(
            "invalid takeover request JSON {}: {e}",
            request_path.display()
        )
    })?;

    let record = svc
        .record_takeover(&checkpoint_path, &req)
        .map_err(|e| e.to_string())?;
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&record).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "record-takeover: actor={} state={:?} frozen={} sha256={}",
            record.actor_id,
            record.workflow_state_after,
            record.automation_frozen,
            record.record_sha256
        );
    }
    Ok(0)
}

fn run_release_procedure_subcmd(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    rest: &[String],
) -> Result<i32, String> {
    let mut checkpoint: Option<PathBuf> = None;
    let mut out: Option<PathBuf> = None;
    let mut mode = ReleaseMode::DryRun;
    let mut saw_mode = false;
    let mut format = "text".to_string();

    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--checkpoint" if i + 1 < rest.len() => {
                checkpoint = Some(PathBuf::from(&rest[i + 1]));
                i += 2;
            }
            "--out" if i + 1 < rest.len() => {
                out = Some(PathBuf::from(&rest[i + 1]));
                i += 2;
            }
            "--dry-run" => {
                if saw_mode && mode != ReleaseMode::DryRun {
                    return Err("pass either --dry-run or --execute, not both".into());
                }
                mode = ReleaseMode::DryRun;
                saw_mode = true;
                i += 1;
            }
            "--execute" => {
                if saw_mode && mode != ReleaseMode::Execute {
                    return Err("pass either --dry-run or --execute, not both".into());
                }
                mode = ReleaseMode::Execute;
                saw_mode = true;
                i += 1;
            }
            "--format" if i + 1 < rest.len() => {
                let val = rest[i + 1].as_str();
                if !matches!(val, "json" | "text") {
                    return Err(format!("--format must be json or text, got {val:?}"));
                }
                format = val.to_string();
                i += 2;
            }
            other => {
                return Err(format!(
                    "release-procedure: unexpected argument {other:?}\nusage: forge-repo release-procedure --checkpoint <path> [--out <path>] [--dry-run | --execute] [--format json|text]"
                ));
            }
        }
    }

    let checkpoint_path =
        checkpoint.ok_or_else(|| "release-procedure requires --checkpoint <path>".to_string())?;
    let report = svc
        .run_release_procedure(&checkpoint_path, out.as_deref(), mode)
        .map_err(|e| e.to_string())?;

    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "release-procedure: mode={:?} succeeded={} steps={} restarts={}",
            report.mode,
            report.succeeded,
            report.steps.len(),
            report.restarts_recorded.join(",")
        );
    }
    Ok(if report.succeeded { 0 } else { 1 })
}

fn run_pre_ci_gate_subcmd(
    svc: &RepoToolsService<SystemRepoFs, SystemRepoProcess>,
    rest: &[String],
) -> Result<i32, String> {
    let mut base_ref = "origin/main".to_string();
    let mut candidate_ref = "HEAD".to_string();
    let mut max_files = DEFAULT_REVIEW_MAX_FILES;
    let mut max_changed_lines = DEFAULT_REVIEW_MAX_CHANGED_LINES;
    let mut checklist_file: Option<PathBuf> = None;
    let mut run_focused_tests = false;
    let mut format = "text".to_string();

    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--base" if i + 1 < rest.len() => {
                base_ref = rest[i + 1].clone();
                i += 2;
            }
            "--candidate" if i + 1 < rest.len() => {
                candidate_ref = rest[i + 1].clone();
                i += 2;
            }
            "--max-files" if i + 1 < rest.len() => {
                max_files = rest[i + 1]
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-files {:?}", rest[i + 1]))?;
                i += 2;
            }
            "--max-lines" if i + 1 < rest.len() => {
                max_changed_lines = rest[i + 1]
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-lines {:?}", rest[i + 1]))?;
                i += 2;
            }
            "--checklist" if i + 1 < rest.len() => {
                checklist_file = Some(PathBuf::from(&rest[i + 1]));
                i += 2;
            }
            "--run-tests" => {
                run_focused_tests = true;
                i += 1;
            }
            "--format" if i + 1 < rest.len() => {
                let val = rest[i + 1].as_str();
                if !matches!(val, "json" | "text") {
                    return Err(format!("--format must be json or text, got {val:?}"));
                }
                format = val.to_string();
                i += 2;
            }
            other => {
                return Err(format!(
                    "pre-ci-gate: unexpected argument {other:?}\nusage: forge-repo pre-ci-gate [--base <ref>] [--candidate <ref>] [--max-files <n>] [--max-lines <n>] [--checklist <json>] [--run-tests] [--format json|text]"
                ));
            }
        }
    }

    let checklist: Option<DeployChecklistInput> = match checklist_file {
        Some(path) => {
            let raw = fs::read_to_string(&path)
                .map_err(|e| format!("failed to read checklist {}: {e}", path.display()))?;
            Some(
                serde_json::from_str(&raw)
                    .map_err(|e| format!("invalid checklist JSON {}: {e}", path.display()))?,
            )
        }
        None => None,
    };

    let input = PreCiGateInput {
        base_ref,
        candidate_ref,
        budget: ReviewSizeBudget {
            max_files,
            max_changed_lines,
        },
        checklist,
        run_focused_tests,
    };
    let report = svc.run_pre_ci_gate(&input).map_err(|e| e.to_string())?;
    if format == "json" {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "pre-ci-gate: verdict={:?} files={} lines={} slices={} focused_packages={}",
            report.verdict,
            report.review_plan.total_files,
            report.review_plan.total_added + report.review_plan.total_deleted,
            report.review_plan.slices.len(),
            report.focused_packages.len()
        );
        for err in &report.errors {
            eprintln!("WARN/ERR: {err}");
        }
    }
    Ok(match report.verdict {
        PreCiGateVerdict::Pass => 0,
        PreCiGateVerdict::SplitRequired => 2,
        PreCiGateVerdict::Failed => 1,
    })
}
