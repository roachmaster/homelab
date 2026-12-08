//! Post-mortem Item 1: fast pre-CI review gate and deployment contract checklist.
//!
//! Runs before expensive CI:
//! 1. Evaluates diff size and partitions oversized diffs by area so reviewers
//!    inspect bounded slices instead of escalating on a single partial look.
//! 2. Plans focused `cargo test` commands for changed crates and direct dependents.
//! 3. Enforces the 4 deployment contract checks baked in from the 2026-11-22
//!    consolidation post-mortem (config path present, HTTP 401 vs 403, entry
//!    bridge restart dependency, and bounded startup grace period).

use crate::affected_build::select_one_hop_affected;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

pub const DEFAULT_REVIEW_MAX_FILES: usize = 20;
pub const DEFAULT_REVIEW_MAX_CHANGED_LINES: usize = 1500;
pub const MAX_STARTUP_GRACE_SECONDS: u64 = 120;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSizeBudget {
    pub max_files: usize,
    pub max_changed_lines: usize,
}

impl Default for ReviewSizeBudget {
    fn default() -> Self {
        Self {
            max_files: DEFAULT_REVIEW_MAX_FILES,
            max_changed_lines: DEFAULT_REVIEW_MAX_CHANGED_LINES,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffFileStat {
    pub path: String,
    pub added: usize,
    pub deleted: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewSlice {
    pub area: String,
    pub files: Vec<String>,
    pub added: usize,
    pub deleted: usize,
    pub exceeds_single_slice_budget: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffReviewPlan {
    pub total_files: usize,
    pub total_added: usize,
    pub total_deleted: usize,
    pub needs_split: bool,
    pub budget: ReviewSizeBudget,
    pub slices: Vec<ReviewSlice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployChecklistInput {
    pub generated_config_path: String,
    #[serde(default)]
    pub verify_config_path_exists: bool,
    pub expected_unauth_http_status: u16,
    pub restart_services: Vec<String>,
    pub entry_bridge_dependency: Option<String>,
    pub startup_grace_seconds: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecklistFinding {
    pub check_id: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeployChecklistReport {
    pub passed: bool,
    pub findings: Vec<ChecklistFinding>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreCiGateInput {
    pub base_ref: String,
    pub candidate_ref: String,
    pub budget: ReviewSizeBudget,
    pub checklist: Option<DeployChecklistInput>,
    pub run_focused_tests: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreCiGateVerdict {
    Pass,
    SplitRequired,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreCiGateReport {
    pub verdict: PreCiGateVerdict,
    pub review_plan: DiffReviewPlan,
    pub checklist: Option<DeployChecklistReport>,
    pub focused_packages: Vec<String>,
    pub focused_commands: Vec<Vec<String>>,
    pub focused_tests_passed: Option<bool>,
    pub errors: Vec<String>,
}

/// Parse `git diff --numstat` output into structured per-file counts.
pub fn parse_git_numstat(output: &str) -> Result<Vec<DiffFileStat>, RepoToolError> {
    let mut stats = Vec::new();
    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let mut parts = line.splitn(3, '\t');
        let added_raw = parts
            .next()
            .ok_or_else(|| RepoToolError::Config(format!("malformed numstat line: {line:?}")))?;
        let deleted_raw = parts
            .next()
            .ok_or_else(|| RepoToolError::Config(format!("malformed numstat line: {line:?}")))?;
        let path_raw = parts
            .next()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| RepoToolError::Config(format!("malformed numstat line: {line:?}")))?;
        let added = if added_raw == "-" {
            0
        } else {
            added_raw.parse::<usize>().map_err(|_| {
                RepoToolError::Config(format!("invalid numstat added count in {line:?}"))
            })?
        };
        let deleted = if deleted_raw == "-" {
            0
        } else {
            deleted_raw.parse::<usize>().map_err(|_| {
                RepoToolError::Config(format!("invalid numstat deleted count in {line:?}"))
            })?
        };
        stats.push(DiffFileStat {
            path: path_raw.to_string(),
            added,
            deleted,
        });
    }
    Ok(stats)
}

/// Group a changed repository path into its logical review area.
pub fn area_for_path(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    if let Some(rest) = normalized.strip_prefix("src/rust/") {
        let mut components = rest.split('/');
        if let Some(first) = components.next().filter(|s| !s.is_empty()) {
            let package = components.next().filter(|s| s.starts_with("forge-"));
            return format!("crate:{}", package.unwrap_or(first));
        }
    }
    let mut comps = normalized.split('/').filter(|s| !s.is_empty());
    match (comps.next(), comps.next()) {
        (Some(a), Some(b)) => format!("{a}/{b}"),
        (Some(a), None) => a.to_string(),
        _ => "root".to_string(),
    }
}

/// Partition changed files into area-scoped review slices and detect oversized diffs.
pub fn evaluate_diff_size(
    stats: &[DiffFileStat],
    budget: &ReviewSizeBudget,
) -> Result<DiffReviewPlan, RepoToolError> {
    if budget.max_files == 0 || budget.max_changed_lines == 0 {
        return Err(RepoToolError::Config(
            "review budget max_files and max_changed_lines must be > 0".into(),
        ));
    }
    let mut grouped: BTreeMap<String, (Vec<String>, usize, usize)> = BTreeMap::new();
    let mut total_added = 0usize;
    let mut total_deleted = 0usize;
    for stat in stats {
        let area = area_for_path(&stat.path);
        let entry = grouped.entry(area).or_insert_with(|| (Vec::new(), 0, 0));
        entry.0.push(stat.path.clone());
        entry.1 += stat.added;
        entry.2 += stat.deleted;
        total_added += stat.added;
        total_deleted += stat.deleted;
    }
    let slices: Vec<ReviewSlice> = grouped
        .into_iter()
        .map(|(area, (mut files, added, deleted))| {
            files.sort();
            let exceeds =
                files.len() > budget.max_files || added + deleted > budget.max_changed_lines;
            ReviewSlice {
                area,
                files,
                added,
                deleted,
                exceeds_single_slice_budget: exceeds,
            }
        })
        .collect();
    let total_files = stats.len();
    let needs_split =
        total_files > budget.max_files || (total_added + total_deleted) > budget.max_changed_lines;
    Ok(DiffReviewPlan {
        total_files,
        total_added,
        total_deleted,
        needs_split,
        budget: budget.clone(),
        slices,
    })
}

fn has_parent_dir(path: &str) -> bool {
    Path::new(path)
        .components()
        .any(|c| matches!(c, Component::ParentDir))
}

/// Evaluate the 4 post-mortem deployment checklist invariants purely.
pub fn evaluate_deploy_contract_checklist(input: &DeployChecklistInput) -> DeployChecklistReport {
    let mut findings = Vec::new();

    let cfg_trimmed = input.generated_config_path.trim();
    let cfg_ok = !cfg_trimmed.is_empty() && !has_parent_dir(cfg_trimmed);
    findings.push(ChecklistFinding {
        check_id: "config_path_present".into(),
        passed: cfg_ok,
        detail: if cfg_ok {
            format!("generated config path specified: {cfg_trimmed}")
        } else {
            "generated_config_path is empty or contains '..' traversal".into()
        },
    });

    let status_ok = input.expected_unauth_http_status == 401;
    findings.push(ChecklistFinding {
        check_id: "http_401_not_403".into(),
        passed: status_ok,
        detail: if status_ok {
            "unauthenticated contract expects HTTP 401".into()
        } else {
            format!(
                "expected_unauth_http_status must be 401, got {}",
                input.expected_unauth_http_status
            )
        },
    });

    let bridge_ok = if input.restart_services.is_empty() {
        true
    } else {
        input
            .entry_bridge_dependency
            .as_deref()
            .is_some_and(|dep| !dep.trim().is_empty())
    };
    findings.push(ChecklistFinding {
        check_id: "entry_bridge_restart_dep".into(),
        passed: bridge_ok,
        detail: if bridge_ok {
            match input.entry_bridge_dependency.as_deref() {
                Some(dep) => format!("entry bridge dependency listed: {}", dep.trim()),
                None => "no service restarts requested".into(),
            }
        } else {
            "restart_services requires non-empty entry_bridge_dependency".into()
        },
    });

    let grace_ok = (1..=MAX_STARTUP_GRACE_SECONDS).contains(&input.startup_grace_seconds);
    findings.push(ChecklistFinding {
        check_id: "startup_grace_period".into(),
        passed: grace_ok,
        detail: if grace_ok {
            format!(
                "startup observation grace period is {}s (1..={MAX_STARTUP_GRACE_SECONDS}s)",
                input.startup_grace_seconds
            )
        } else {
            format!(
                "startup_grace_seconds must be within 1..={MAX_STARTUP_GRACE_SECONDS}s, got {}s",
                input.startup_grace_seconds
            )
        },
    });

    let passed = findings.iter().all(|f| f.passed);
    DeployChecklistReport { passed, findings }
}

/// Derive focused Rust package names from changed paths and an optional AST graph.
pub fn plan_focused_packages(
    stats: &[DiffFileStat],
    graph: Option<&Value>,
    repo_root: &Path,
) -> Result<Vec<String>, RepoToolError> {
    if let Some(graph) = graph {
        let changed: Vec<String> = stats.iter().map(|s| s.path.clone()).collect();
        let selected =
            select_one_hop_affected(graph, &changed, None, "test", "all", true, repo_root)?;
        let mut pkgs: BTreeSet<String> = selected["selected_rust_crates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if !pkgs.is_empty() {
            return Ok(pkgs.into_iter().collect());
        }
        pkgs.extend(stats.iter().filter_map(|s| {
            area_for_path(&s.path)
                .strip_prefix("crate:")
                .map(str::to_string)
        }));
        return Ok(pkgs.into_iter().collect());
    }

    let pkgs: BTreeSet<String> = stats
        .iter()
        .filter_map(|s| {
            area_for_path(&s.path)
                .strip_prefix("crate:")
                .map(str::to_string)
        })
        .collect();
    Ok(pkgs.into_iter().collect())
}

fn build_focused_commands(packages: &[String]) -> Vec<Vec<String>> {
    packages
        .iter()
        .map(|pkg| {
            vec![
                "cargo".into(),
                "test".into(),
                "--manifest-path".into(),
                "src/rust/Cargo.toml".into(),
                "--offline".into(),
                "--locked".into(),
                "-p".into(),
                pkg.clone(),
            ]
        })
        .collect()
}

/// Execute the pre-CI gate over injected `RepoFs` and `RepoProc` ports.
pub fn run_pre_ci_gate<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    graph: Option<&Value>,
    input: &PreCiGateInput,
) -> Result<PreCiGateReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<
        Request = RepoProcRequest,
        Response = crate::ports::RepoProcResponse,
        Error = RepoToolError,
    >,
{
    if input.base_ref.trim().is_empty() || input.candidate_ref.trim().is_empty() {
        return Err(RepoToolError::Config(
            "base_ref and candidate_ref must be non-empty".into(),
        ));
    }
    let range = format!("{}..{}", input.base_ref.trim(), input.candidate_ref.trim());
    let mut req = RepoProcRequest::captured("git", vec!["diff".into(), "--numstat".into(), range]);
    req.cwd = Some(repo_root.to_path_buf());
    let resp = proc.execute(req)?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git diff --numstat failed (exit {}): {}",
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }
    let stats = parse_git_numstat(&resp.stdout_str())?;
    let review_plan = evaluate_diff_size(&stats, &input.budget)?;

    let mut errors = Vec::new();
    let checklist = match &input.checklist {
        None => None,
        Some(chk) => {
            let mut report = evaluate_deploy_contract_checklist(chk);
            if chk.verify_config_path_exists {
                let candidate =
                    resolve_under_repo(repo_root, Path::new(chk.generated_config_path.trim()));
                let exists = matches!(
                    fs.execute(RepoFsRequest::IsFile(candidate.clone()))?,
                    RepoFsResponse::Bool(true)
                );
                if !exists {
                    if let Some(finding) = report
                        .findings
                        .iter_mut()
                        .find(|f| f.check_id == "config_path_present")
                    {
                        finding.passed = false;
                        finding.detail = format!(
                            "generated config file does not exist: {}",
                            candidate.display()
                        );
                    }
                    report.passed = false;
                }
            }
            for f in &report.findings {
                if !f.passed {
                    errors.push(format!("{}: {}", f.check_id, f.detail));
                }
            }
            Some(report)
        }
    };

    let peers = crate::workspaces::peers(fs, proc, &repo_root.join("src/rust"))?;
    let compilation = if graph.is_none() && peers.is_some() {
        Some(crate::ast_graph::build_compilation_graph(
            fs, proc, repo_root,
        )?)
    } else {
        None
    };
    let focused_packages =
        plan_focused_packages(&stats, graph.or(compilation.as_ref()), repo_root)?;
    let mut focused_commands = build_focused_commands(&focused_packages);
    if let Some(inventory) = &peers {
        for (pkg, cmd) in focused_packages.iter().zip(&mut focused_commands) {
            cmd[3] = inventory
                .owner(pkg)?
                .strip_prefix(repo_root)
                .map_err(|e| RepoToolError::Config(e.to_string()))?
                .display()
                .to_string();
        }
    }

    let checklist_ok = checklist.as_ref().is_none_or(|c| c.passed);
    let mut focused_tests_passed = None;
    if input.run_focused_tests && checklist_ok && !focused_commands.is_empty() {
        let mut all_ok = true;
        for cmd in &focused_commands {
            let mut test_req = RepoProcRequest::captured(&cmd[0], cmd[1..].to_vec());
            test_req.cwd = Some(repo_root.to_path_buf());
            let test_resp = proc.execute(test_req)?;
            if test_resp.exit_code != 0 {
                all_ok = false;
                errors.push(format!(
                    "focused test failed (exit {}): {}",
                    test_resp.exit_code,
                    cmd.join(" ")
                ));
            }
        }
        focused_tests_passed = Some(all_ok);
    }

    if review_plan.needs_split {
        errors.push(format!(
            "diff exceeds review budget ({} files / {} lines vs limit {}/{}): split into {} area slice(s)",
            review_plan.total_files,
            review_plan.total_added + review_plan.total_deleted,
            review_plan.budget.max_files,
            review_plan.budget.max_changed_lines,
            review_plan.slices.len(),
        ));
    }

    let verdict = if !checklist_ok || focused_tests_passed == Some(false) {
        PreCiGateVerdict::Failed
    } else if review_plan.needs_split {
        PreCiGateVerdict::SplitRequired
    } else {
        PreCiGateVerdict::Pass
    };

    Ok(PreCiGateReport {
        verdict,
        review_plan,
        checklist,
        focused_packages,
        focused_commands,
        focused_tests_passed,
        errors,
    })
}

/// Resolve an input path relative to `repo_root` when not already absolute.
pub fn resolve_under_repo(repo_root: &Path, raw: &Path) -> PathBuf {
    if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        repo_root.join(raw)
    }
}

#[cfg(test)]
#[path = "pre_ci_gate_test.rs"]
mod tests;
