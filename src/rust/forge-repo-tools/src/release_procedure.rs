//! Post-mortem Item 3: one tested release procedure covering merge, branch cleanup,
//! and portal deployment with all 4 deployment contract checks baked in.

use crate::ast_graph::sha256_hex;
use crate::error::RepoToolError;
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use crate::pre_ci_gate::{
    evaluate_deploy_contract_checklist, resolve_under_repo, DeployChecklistInput,
    DeployChecklistReport,
};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryCheckpoint {
    pub version: u32,
    pub release_id: String,
    pub actor: String,
    pub recorded_at: String,
    pub source_branch: String,
    pub target_branch: String,
    pub candidate_commit: String,
    pub expected_main: String,
    pub cleanup_branches: Vec<String>,
    pub deploy: DeployChecklistInput,
    pub portal_api_unit: String,
    pub portal_web_unit: String,
    pub probe_url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseMode {
    DryRun,
    Execute,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseStepKind {
    PreflightChecklist,
    VerifyMainHead,
    MergeCandidate,
    BranchCleanup,
    RestartPortalApi,
    RestartPortalWeb,
    RestartEntryBridge,
    ObserveStartupGrace,
    VerifyUnauthHttp401,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseStepRecord {
    pub step: ReleaseStepKind,
    pub command: Vec<String>,
    pub status: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseProcedureReport {
    pub version: u32,
    pub mode: ReleaseMode,
    pub actor: String,
    pub recorded_at: String,
    pub checkpoint_sha256: String,
    pub candidate_commit: String,
    pub merged_commit: Option<String>,
    pub cleaned_branches: Vec<String>,
    pub restarts_recorded: Vec<String>,
    pub checklist: DeployChecklistReport,
    pub steps: Vec<ReleaseStepRecord>,
    pub succeeded: bool,
}

fn is_sha40(value: &str) -> bool {
    value.len() == 40
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_protected_branch(branch: &str) -> bool {
    let trimmed = branch.trim();
    trimmed == "main" || trimmed == "master" || trimmed.starts_with("feature/")
}

fn require_non_empty(value: &str, name: &str) -> Result<(), RepoToolError> {
    if value.trim().is_empty() {
        return Err(RepoToolError::Config(format!(
            "delivery checkpoint field `{name}` must be non-empty"
        )));
    }
    Ok(())
}

/// Validate a delivery checkpoint and its baked-in 4 deployment checks before I/O.
pub fn validate_delivery_checkpoint(
    cp: &DeliveryCheckpoint,
) -> Result<DeployChecklistReport, RepoToolError> {
    if cp.version != 1 {
        return Err(RepoToolError::Config(format!(
            "unsupported delivery checkpoint version {}, expected 1",
            cp.version
        )));
    }
    require_non_empty(&cp.release_id, "release_id")?;
    require_non_empty(&cp.actor, "actor")?;
    require_non_empty(&cp.recorded_at, "recorded_at")?;
    require_non_empty(&cp.source_branch, "source_branch")?;
    require_non_empty(&cp.portal_api_unit, "portal_api_unit")?;
    require_non_empty(&cp.portal_web_unit, "portal_web_unit")?;
    require_non_empty(&cp.probe_url, "probe_url")?;

    if cp.target_branch.trim() != "main" {
        return Err(RepoToolError::Config(format!(
            "release target_branch must be \"main\", got {:?}",
            cp.target_branch
        )));
    }
    if !is_sha40(&cp.candidate_commit) || !is_sha40(&cp.expected_main) {
        return Err(RepoToolError::Config(
            "candidate_commit and expected_main must be 40-char lowercase hex SHAs".into(),
        ));
    }
    for branch in &cp.cleanup_branches {
        if branch.trim().is_empty() || is_protected_branch(branch) {
            return Err(RepoToolError::Config(format!(
                "refusing protected or empty cleanup branch {branch:?}"
            )));
        }
    }
    if !(cp.probe_url.starts_with("https://") || cp.probe_url.starts_with("http://"))
        || cp.probe_url.chars().any(char::is_whitespace)
    {
        return Err(RepoToolError::Config(format!(
            "invalid probe_url {:?}",
            cp.probe_url
        )));
    }

    let checklist = evaluate_deploy_contract_checklist(&cp.deploy);
    if !checklist.passed {
        let reasons: Vec<String> = checklist
            .findings
            .iter()
            .filter(|f| !f.passed)
            .map(|f| format!("{}: {}", f.check_id, f.detail))
            .collect();
        return Err(RepoToolError::Violation(format!(
            "release deployment checklist failed: {}",
            reasons.join("; ")
        )));
    }
    Ok(checklist)
}

fn restart_units(cp: &DeliveryCheckpoint) -> Result<Vec<(ReleaseStepKind, String)>, RepoToolError> {
    let bridge = cp
        .deploy
        .entry_bridge_dependency
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            RepoToolError::Violation("entry_bridge_dependency is required for release".into())
        })?;
    Ok(vec![
        (
            ReleaseStepKind::RestartPortalApi,
            cp.portal_api_unit.trim().to_string(),
        ),
        (
            ReleaseStepKind::RestartPortalWeb,
            cp.portal_web_unit.trim().to_string(),
        ),
        (ReleaseStepKind::RestartEntryBridge, bridge.to_string()),
    ])
}

/// Build the ordered release step plan before executing or rehearsing anything.
pub fn build_release_plan(
    cp: &DeliveryCheckpoint,
) -> Result<Vec<ReleaseStepRecord>, RepoToolError> {
    validate_delivery_checkpoint(cp)?;
    let mut steps = vec![
        ReleaseStepRecord {
            step: ReleaseStepKind::PreflightChecklist,
            command: vec![
                "check".into(),
                cp.deploy.generated_config_path.trim().to_string(),
                format!("HTTP={}", cp.deploy.expected_unauth_http_status),
                format!("grace={}s", cp.deploy.startup_grace_seconds),
            ],
            status: "planned".into(),
            detail: "4-point deployment checklist validated".into(),
        },
        ReleaseStepRecord {
            step: ReleaseStepKind::VerifyMainHead,
            command: vec!["git".into(), "rev-parse".into(), "refs/heads/main".into()],
            status: "planned".into(),
            detail: format!("expect {}", cp.expected_main),
        },
        ReleaseStepRecord {
            step: ReleaseStepKind::MergeCandidate,
            command: vec![
                "git".into(),
                "merge".into(),
                "--ff-only".into(),
                cp.candidate_commit.clone(),
            ],
            status: "planned".into(),
            detail: format!("fast-forward {} into main", cp.source_branch),
        },
    ];

    for branch in &cp.cleanup_branches {
        steps.push(ReleaseStepRecord {
            step: ReleaseStepKind::BranchCleanup,
            command: vec!["git".into(), "branch".into(), "-d".into(), branch.clone()],
            status: "planned".into(),
            detail: format!("remove merged temporary branch {branch}"),
        });
    }

    for (kind, unit) in restart_units(cp)? {
        steps.push(ReleaseStepRecord {
            step: kind,
            command: vec!["systemctl".into(), "restart".into(), unit.clone()],
            status: "planned".into(),
            detail: format!("restart {unit}"),
        });
    }

    steps.push(ReleaseStepRecord {
        step: ReleaseStepKind::ObserveStartupGrace,
        command: vec![
            "systemctl".into(),
            "is-active".into(),
            "--wait".into(),
            cp.portal_web_unit.trim().to_string(),
        ],
        status: "planned".into(),
        detail: format!(
            "allow {}s startup grace window before fatal judgment",
            cp.deploy.startup_grace_seconds
        ),
    });

    steps.push(ReleaseStepRecord {
        step: ReleaseStepKind::VerifyUnauthHttp401,
        command: vec![
            "curl".into(),
            "-sS".into(),
            "-o".into(),
            "/dev/null".into(),
            "-w".into(),
            "%{http_code}".into(),
            cp.probe_url.clone(),
        ],
        status: "planned".into(),
        detail: "expect unauthenticated HTTP 401".into(),
    });

    Ok(steps)
}

fn run_step_cmd<P>(
    proc: &P,
    repo_root: &Path,
    cmd: &[String],
) -> Result<RepoProcResponse, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let (program, args) = cmd
        .split_first()
        .ok_or_else(|| RepoToolError::Config("empty release command".into()))?;
    let mut req = RepoProcRequest::captured(program, args.to_vec());
    req.cwd = Some(repo_root.to_path_buf());
    let resp = proc.execute(req)?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "{} exited {}: {}",
            cmd.join(" "),
            resp.exit_code,
            resp.stderr_str().trim()
        )));
    }
    Ok(resp)
}

/// Rehearse (dry-run) or execute the release procedure from a delivery checkpoint.
pub fn run_release_procedure<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    checkpoint_path: &Path,
    record_out: Option<&Path>,
    mode: ReleaseMode,
) -> Result<ReleaseProcedureReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let resolved_cp = resolve_under_repo(repo_root, checkpoint_path);
    let raw = match fs.execute(RepoFsRequest::ReadBytes(resolved_cp.clone()))? {
        RepoFsResponse::Bytes(bytes) => bytes,
        _ => return Err(RepoToolError::Io("unexpected ReadBytes response".into())),
    };
    let checkpoint_sha256 = sha256_hex(&raw);
    let cp: DeliveryCheckpoint = serde_json::from_slice(&raw).map_err(|e| {
        RepoToolError::Config(format!(
            "invalid delivery checkpoint {}: {e}",
            resolved_cp.display()
        ))
    })?;
    let mut checklist = validate_delivery_checkpoint(&cp)?;
    if cp.deploy.verify_config_path_exists {
        let cfg_path =
            resolve_under_repo(repo_root, Path::new(cp.deploy.generated_config_path.trim()));
        if !matches!(
            fs.execute(RepoFsRequest::IsFile(cfg_path.clone()))?,
            RepoFsResponse::Bool(true)
        ) {
            if let Some(finding) = checklist
                .findings
                .iter_mut()
                .find(|f| f.check_id == "config_path_present")
            {
                finding.passed = false;
                finding.detail = format!(
                    "generated config file does not exist: {}",
                    cfg_path.display()
                );
            }
            return Err(RepoToolError::Violation(format!(
                "generated config missing: {}",
                cfg_path.display()
            )));
        }
    }

    let mut steps = build_release_plan(&cp)?;
    let mut seen_restarts = BTreeSet::new();
    let mut restarts_recorded = Vec::new();
    let mut cleaned_branches = Vec::new();
    let mut merged_commit = None;

    if mode == ReleaseMode::DryRun {
        for step in &mut steps {
            step.status = "rehearsed".into();
            if matches!(
                step.step,
                ReleaseStepKind::RestartPortalApi
                    | ReleaseStepKind::RestartPortalWeb
                    | ReleaseStepKind::RestartEntryBridge
            ) {
                if let Some(unit) = step.command.get(2) {
                    if seen_restarts.insert(unit.clone()) {
                        restarts_recorded.push(unit.clone());
                    }
                }
            }
        }
    } else {
        for step in &mut steps {
            match step.step {
                ReleaseStepKind::PreflightChecklist => {
                    step.status = "passed".into();
                }
                ReleaseStepKind::VerifyMainHead => {
                    let resp = run_step_cmd(proc, repo_root, &step.command)?;
                    let head = resp.stdout_str().trim().to_string();
                    if head != cp.expected_main {
                        return Err(RepoToolError::Violation(format!(
                            "main head mismatch: expected {}, observed {head:?}",
                            cp.expected_main
                        )));
                    }
                    step.status = "passed".into();
                }
                ReleaseStepKind::MergeCandidate => {
                    run_step_cmd(proc, repo_root, &step.command)?;
                    let head_resp = run_step_cmd(
                        proc,
                        repo_root,
                        &["git".into(), "rev-parse".into(), "HEAD".into()],
                    )?;
                    let merged = head_resp.stdout_str().trim().to_string();
                    if !is_sha40(&merged) {
                        return Err(RepoToolError::Process(format!(
                            "unexpected merged HEAD SHA: {merged:?}"
                        )));
                    }
                    merged_commit = Some(merged);
                    step.status = "passed".into();
                }
                ReleaseStepKind::BranchCleanup => {
                    run_step_cmd(proc, repo_root, &step.command)?;
                    if let Some(branch) = step.command.get(3) {
                        cleaned_branches.push(branch.clone());
                    }
                    step.status = "passed".into();
                }
                ReleaseStepKind::RestartPortalApi
                | ReleaseStepKind::RestartPortalWeb
                | ReleaseStepKind::RestartEntryBridge => {
                    run_step_cmd(proc, repo_root, &step.command)?;
                    if let Some(unit) = step.command.get(2) {
                        if seen_restarts.insert(unit.clone()) {
                            restarts_recorded.push(unit.clone());
                        }
                    }
                    step.status = "passed".into();
                }
                ReleaseStepKind::ObserveStartupGrace => {
                    let resp = run_step_cmd(proc, repo_root, &step.command)?;
                    let state = resp.stdout_str();
                    if !state.trim().is_empty() && state.trim() != "active" {
                        return Err(RepoToolError::Process(format!(
                            "unit {} not active after grace window: {:?}",
                            cp.portal_web_unit,
                            state.trim()
                        )));
                    }
                    step.status = "passed".into();
                }
                ReleaseStepKind::VerifyUnauthHttp401 => {
                    let resp = run_step_cmd(proc, repo_root, &step.command)?;
                    let code_str = resp.stdout_str().trim().to_string();
                    if code_str != "401" {
                        return Err(RepoToolError::Violation(format!(
                            "unauthenticated portal probe returned HTTP {code_str:?}, expected 401"
                        )));
                    }
                    step.status = "passed".into();
                }
            }
        }
    }

    let report = ReleaseProcedureReport {
        version: 1,
        mode,
        actor: cp.actor,
        recorded_at: cp.recorded_at,
        checkpoint_sha256,
        candidate_commit: cp.candidate_commit,
        merged_commit,
        cleaned_branches,
        restarts_recorded,
        checklist,
        steps,
        succeeded: true,
    };

    if let Some(out) = record_out {
        let resolved_out = resolve_under_repo(repo_root, out);
        let mut bytes = serde_json::to_vec_pretty(&report)
            .map_err(|e| RepoToolError::Io(format!("encode release report: {e}")))?;
        bytes.push(b'\n');
        fs.execute(RepoFsRequest::WriteBytes {
            path: resolved_out,
            bytes,
        })?;
    }

    Ok(report)
}

#[cfg(test)]
#[path = "release_procedure_test.rs"]
mod tests;
