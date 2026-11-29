//! Plan-first merge orchestration (`forge-repo merge-orchestrate`).
//!
//! Follows the Forge way and Leonardo's governing Generation-2 decisions:
//! - Expresses and validates `MergePlan` purely from `ConflictContext` + explicit
//!   caller-supplied `CiReconciliationSignal` (`--ci-signal`, zero `forge-jenkins`
//!   dependency in `forge-repo-tools`) BEFORE any mutating I/O.
//! - `SharedSemantic` fast-exits with `status: "needs-decision"` (exit code 3),
//!   `DecisionPayload`, and ZERO mutating calls.
//! - Executes `plan.steps` strictly in order; on the first divergence stops immediately
//!   (zero further steps, never improvising), aborts any in-progress rebase, re-expresses
//!   the live `ConflictContext`, and returns `status: "stopped-diverged"` (exit code 4).
//! - Manual human changes are preserved by default; when paired with
//!   `CiReconciliationSignal::ReconciliationNeeded`, takes the `Reconcile` branch and
//!   returns `status: "reconciled"` (exit code 0).

use crate::cargo_tools::split_shell_words;
use crate::conflict_scan::{
    run_conflict_scan, ClassifiedConflict, ConflictClass, ConflictContext, ConflictScanInput,
    HumanEditEvidence, ScanVerdict,
};
use crate::error::RepoToolError;
use crate::pin_check::validate_git_ref;
use crate::ports::{RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Explicit CI signal supplied by the caller (e.g. obtained from `forge-jenkins`
/// outside `forge-repo-tools`, keeping `forge-repo-tools` decoupled in the DAG).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CiReconciliationSignal {
    ReconciliationNeeded,
    Passed,
    Failed,
}

impl CiReconciliationSignal {
    pub fn parse(raw: &str) -> Result<Self, RepoToolError> {
        match raw.trim() {
            "reconciliation-needed" => Ok(Self::ReconciliationNeeded),
            "passed" => Ok(Self::Passed),
            "failed" => Ok(Self::Failed),
            other => Err(RepoToolError::Config(format!(
                "invalid --ci-signal `{other}` (expected reconciliation-needed | passed | failed)"
            ))),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReconciliationNeeded => "reconciliation-needed",
            Self::Passed => "passed",
            Self::Failed => "failed",
        }
    }
}

/// Ordered, inspectable steps of a validated `MergePlan`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum MergeStep {
    EscalateAsDecision {
        conflicts: Vec<ClassifiedConflict>,
    },
    Rebase {
        base: String,
        candidate: String,
        task_owned_paths: Vec<String>,
    },
    PreserveManual {
        paths: Vec<String>,
        evidence: Vec<HumanEditEvidence>,
    },
    Regenerate {
        command: String,
        paths: Vec<String>,
    },
    Reconcile {
        reason: String,
        manual_paths: Vec<String>,
        evidence: Vec<HumanEditEvidence>,
    },
}

/// Pure, validated continuation plan derived from `ConflictContext` before execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergePlan {
    pub base: String,
    pub candidate: String,
    pub merge_base: String,
    pub scan_verdict: ScanVerdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_signal: Option<CiReconciliationSignal>,
    pub steps: Vec<MergeStep>,
}

impl MergePlan {
    /// Enforce structural invariants on `MergePlan` before any mutation can run.
    pub fn validate(&self) -> Result<(), RepoToolError> {
        validate_git_ref("base", &self.base)?;
        validate_git_ref("candidate", &self.candidate)?;
        validate_git_ref("merge_base", &self.merge_base)?;

        let has_escalation = self
            .steps
            .iter()
            .any(|s| matches!(s, MergeStep::EscalateAsDecision { .. }));
        if has_escalation && self.steps.len() != 1 {
            return Err(RepoToolError::Violation(
                "EscalateAsDecision must be the sole step in MergePlan; no mutating steps allowed alongside it".into(),
            ));
        }

        let mut preserved_paths: BTreeSet<&str> = BTreeSet::new();
        let mut regenerated_paths: BTreeSet<&str> = BTreeSet::new();
        let mut task_owned_paths: BTreeSet<&str> = BTreeSet::new();

        for step in &self.steps {
            match step {
                MergeStep::EscalateAsDecision { conflicts } => {
                    if conflicts.is_empty() {
                        return Err(RepoToolError::Violation(
                            "EscalateAsDecision requires at least one semantic conflict".into(),
                        ));
                    }
                }
                MergeStep::Rebase {
                    base,
                    candidate,
                    task_owned_paths: owned,
                } => {
                    validate_git_ref("rebase.base", base)?;
                    validate_git_ref("rebase.candidate", candidate)?;
                    for p in owned {
                        task_owned_paths.insert(p.as_str());
                    }
                }
                MergeStep::PreserveManual { paths, evidence } => {
                    if paths.is_empty() || evidence.is_empty() {
                        return Err(RepoToolError::Violation(
                            "PreserveManual requires non-empty paths and HumanEditEvidence".into(),
                        ));
                    }
                    for p in paths {
                        preserved_paths.insert(p.as_str());
                    }
                }
                MergeStep::Regenerate { command, paths } => {
                    if command.trim().is_empty() || paths.is_empty() {
                        return Err(RepoToolError::Violation(
                            "Regenerate requires a non-empty generator command and non-empty paths"
                                .into(),
                        ));
                    }
                    for p in paths {
                        regenerated_paths.insert(p.as_str());
                    }
                }
                MergeStep::Reconcile {
                    reason,
                    manual_paths,
                    evidence,
                } => {
                    if reason.trim().is_empty() || manual_paths.is_empty() || evidence.is_empty() {
                        return Err(RepoToolError::Violation(
                            "Reconcile requires non-empty reason, manual_paths, and evidence"
                                .into(),
                        ));
                    }
                }
            }
        }

        for p in &preserved_paths {
            if regenerated_paths.contains(p) || task_owned_paths.contains(p) {
                return Err(RepoToolError::Violation(format!(
                    "contradictory actions planned for path `{p}`"
                )));
            }
        }
        for p in &regenerated_paths {
            if task_owned_paths.contains(p) {
                return Err(RepoToolError::Violation(format!(
                    "contradictory regenerate and task-owned actions planned for path `{p}`"
                )));
            }
        }

        Ok(())
    }

    pub fn is_escalation(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s, MergeStep::EscalateAsDecision { .. }))
    }
}

/// Pure, I/O-free transformation of a validated `ConflictContext` into a validated `MergePlan`.
pub fn build_merge_plan(
    context: &ConflictContext,
    ci_signal: Option<CiReconciliationSignal>,
) -> Result<MergePlan, RepoToolError> {
    context.validate()?;

    let semantic: Vec<ClassifiedConflict> = context
        .conflicts
        .iter()
        .filter(|c| c.class == ConflictClass::SharedSemantic)
        .cloned()
        .collect();
    if !semantic.is_empty() {
        let plan = MergePlan {
            base: context.base.clone(),
            candidate: context.candidate.clone(),
            merge_base: context.merge_base.clone(),
            scan_verdict: context.verdict,
            ci_signal,
            steps: vec![MergeStep::EscalateAsDecision {
                conflicts: semantic,
            }],
        };
        plan.validate()?;
        return Ok(plan);
    }

    if context.conflicts.is_empty() {
        let plan = MergePlan {
            base: context.base.clone(),
            candidate: context.candidate.clone(),
            merge_base: context.merge_base.clone(),
            scan_verdict: context.verdict,
            ci_signal,
            steps: Vec::new(),
        };
        plan.validate()?;
        return Ok(plan);
    }

    let mut task_owned: Vec<String> = Vec::new();
    let mut manual_paths: Vec<String> = Vec::new();
    let mut manual_evidence: Vec<HumanEditEvidence> = Vec::new();
    let mut gen_groups: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for c in &context.conflicts {
        match c.class {
            ConflictClass::TaskOwned => task_owned.push(c.path.clone()),
            ConflictClass::ManualChange => {
                manual_paths.push(c.path.clone());
                if let Some(ev) = &c.evidence.last_human_edit {
                    manual_evidence.push(ev.clone());
                }
            }
            ConflictClass::Generated => {
                let cmd = c.evidence.generator.clone().ok_or_else(|| {
                    RepoToolError::Violation(format!(
                        "generated conflict `{}` missing generator command",
                        c.path
                    ))
                })?;
                gen_groups.entry(cmd).or_default().push(c.path.clone());
            }
            ConflictClass::SharedSemantic => unreachable!("handled above"),
        }
    }

    let mut steps = Vec::new();
    if !task_owned.is_empty() {
        steps.push(MergeStep::Rebase {
            base: context.base.clone(),
            candidate: context.candidate.clone(),
            task_owned_paths: task_owned,
        });
    }
    if !manual_paths.is_empty() {
        steps.push(MergeStep::PreserveManual {
            paths: manual_paths.clone(),
            evidence: manual_evidence.clone(),
        });
    }
    for (command, paths) in gen_groups {
        steps.push(MergeStep::Regenerate { command, paths });
    }
    if !manual_paths.is_empty() && ci_signal == Some(CiReconciliationSignal::ReconciliationNeeded) {
        steps.push(MergeStep::Reconcile {
            reason: "CI signalled reconciliation-needed with manual human edits on base; manual edits preserved and routed through reconciliation branch.".into(),
            manual_paths,
            evidence: manual_evidence,
        });
    }

    let plan = MergePlan {
        base: context.base.clone(),
        candidate: context.candidate.clone(),
        merge_base: context.merge_base.clone(),
        scan_verdict: context.verdict,
        ci_signal,
        steps,
    };
    plan.validate()?;
    Ok(plan)
}

/// Decision payload emitted when `merge-orchestrate` hits a `SharedSemantic` conflict.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionPayload {
    pub base: String,
    pub candidate: String,
    pub merge_base: String,
    pub conflicts: Vec<ClassifiedConflict>,
    pub reason: String,
}

/// Execution record for one completed or failed step of `MergePlan`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepExecution {
    pub index: usize,
    pub step: MergeStep,
    pub exit_code: i32,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Top-level status of `MergeOrchestrateReport`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MergeOrchestrateStatus {
    Clean,
    Completed,
    Reconciled,
    NeedsDecision,
    StoppedDiverged,
    Refused,
}

/// JSON report emitted by `RepoToolsService::merge_orchestrate` and `forge-repo merge-orchestrate`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeOrchestrateReport {
    pub status: MergeOrchestrateStatus,
    pub plan: MergePlan,
    pub executed_steps: Vec<StepExecution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<DecisionPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reexpressed_context: Option<ConflictContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}

impl MergeOrchestrateReport {
    /// Exit codes per Leonardo's governing addendum:
    /// `0` = clean/completed/reconciled, `2` = refused, `3` = needs-decision, `4` = stopped-diverged.
    pub fn exit_code(&self) -> i32 {
        match self.status {
            MergeOrchestrateStatus::Clean
            | MergeOrchestrateStatus::Completed
            | MergeOrchestrateStatus::Reconciled => 0,
            MergeOrchestrateStatus::Refused => 2,
            MergeOrchestrateStatus::NeedsDecision => 3,
            MergeOrchestrateStatus::StoppedDiverged => 4,
        }
    }
}

/// Input context for `RepoToolsService::merge_orchestrate`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeOrchestrateInput {
    pub scan: ConflictScanInput,
    #[serde(default)]
    pub ci_signal: Option<CiReconciliationSignal>,
    /// Optional pre-scanned `ConflictContext` (validated purely before execution).
    #[serde(default)]
    pub precomputed_context: Option<ConflictContext>,
}

impl MergeOrchestrateInput {
    pub fn new(scan: ConflictScanInput) -> Result<Self, RepoToolError> {
        scan.validate()?;
        Ok(Self {
            scan,
            ci_signal: None,
            precomputed_context: None,
        })
    }

    pub fn validate(&self) -> Result<(), RepoToolError> {
        self.scan.validate()?;
        if let Some(ctx) = &self.precomputed_context {
            ctx.validate()?;
        }
        Ok(())
    }
}

/// Execute `forge-repo merge-orchestrate` strictly over the `RepoProcRequest` `IoClient` port.
///
/// 1. Validates `input`, obtains `ConflictContext`, builds & validates `MergePlan` BEFORE any mutation.
/// 2. Semantic conflicts fast-exit with `status: "needs-decision"` (exit 3) and zero mutations.
/// 3. Clean scans fast-exit with `status: "clean"` (exit 0) and zero mutations.
/// 4. Dirty working tree refuses (`status: "refused"`, exit 2) before step 0.
/// 5. Executes steps strictly in order; on first divergence stops immediately, aborts any
///    in-progress rebase, re-expresses `ConflictContext`, and returns `stopped-diverged` (exit 4).
pub fn run_merge_orchestrate<P>(
    proc: &P,
    repo_root: &Path,
    input: &MergeOrchestrateInput,
) -> Result<MergeOrchestrateReport, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    input.validate()?;

    let context = match &input.precomputed_context {
        Some(ctx) => ctx.clone(),
        None => run_conflict_scan(proc, repo_root, &input.scan)?,
    };
    let plan = build_merge_plan(&context, input.ci_signal)?;

    // Fast-exit on SharedSemantic: zero mutations.
    if let Some(MergeStep::EscalateAsDecision { conflicts }) = plan.steps.first() {
        return Ok(MergeOrchestrateReport {
            status: MergeOrchestrateStatus::NeedsDecision,
            decision: Some(DecisionPayload {
                base: plan.base.clone(),
                candidate: plan.candidate.clone(),
                merge_base: plan.merge_base.clone(),
                conflicts: conflicts.clone(),
                reason:
                    "Shared semantic conflict requires owner judgment; zero mutations executed."
                        .into(),
            }),
            plan,
            executed_steps: Vec::new(),
            reexpressed_context: None,
            refusal: None,
        });
    }

    // Clean scan: zero mutations.
    if plan.steps.is_empty() {
        return Ok(MergeOrchestrateReport {
            status: MergeOrchestrateStatus::Clean,
            plan,
            executed_steps: Vec::new(),
            decision: None,
            reexpressed_context: None,
            refusal: None,
        });
    }

    // Dirty-tree guard before step 0.
    let status = git_run(proc, repo_root, vec!["status".into(), "--porcelain".into()])?;
    if status.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git status --porcelain failed: {}",
            status.stderr_str().trim()
        )));
    }
    if !status.stdout_str().trim().is_empty() {
        return Ok(MergeOrchestrateReport {
            status: MergeOrchestrateStatus::Refused,
            plan,
            executed_steps: Vec::new(),
            decision: None,
            reexpressed_context: None,
            refusal: Some("dirty-tree".into()),
        });
    }

    let mut executed = Vec::new();
    let mut reconciled = false;

    for (index, step) in plan.steps.iter().enumerate() {
        let step_result = execute_step(proc, repo_root, &plan.base, step)?;
        let failed = step_result.exit_code != 0;
        let was_rebase = matches!(step, MergeStep::Rebase { .. });
        if !failed && matches!(step, MergeStep::Reconcile { .. }) {
            reconciled = true;
        }
        executed.push(StepExecution {
            index,
            step: step.clone(),
            exit_code: step_result.exit_code,
            outcome: if failed {
                "diverged".into()
            } else {
                "ok".into()
            },
            detail: step_result.detail,
        });

        if failed {
            if was_rebase {
                let _ = git_run(proc, repo_root, vec!["rebase".into(), "--abort".into()]);
            }
            let reexpressed = run_conflict_scan(proc, repo_root, &input.scan).ok();
            return Ok(MergeOrchestrateReport {
                status: MergeOrchestrateStatus::StoppedDiverged,
                plan,
                executed_steps: executed,
                decision: None,
                reexpressed_context: reexpressed,
                refusal: None,
            });
        }
    }

    Ok(MergeOrchestrateReport {
        status: if reconciled {
            MergeOrchestrateStatus::Reconciled
        } else {
            MergeOrchestrateStatus::Completed
        },
        plan,
        executed_steps: executed,
        decision: None,
        reexpressed_context: None,
        refusal: None,
    })
}

struct StepOutcome {
    exit_code: i32,
    detail: Option<String>,
}

fn execute_step<P>(
    proc: &P,
    repo_root: &Path,
    base: &str,
    step: &MergeStep,
) -> Result<StepOutcome, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    match step {
        MergeStep::EscalateAsDecision { .. } => {
            unreachable!("EscalateAsDecision exits before step execution")
        }
        MergeStep::Rebase {
            base: rebase_base,
            candidate,
            ..
        } => {
            let resp = git_run(
                proc,
                repo_root,
                vec!["rebase".into(), rebase_base.clone(), candidate.clone()],
            )?;
            Ok(StepOutcome {
                exit_code: resp.exit_code,
                detail: non_empty(resp.stderr_str()),
            })
        }
        MergeStep::PreserveManual { paths, .. } => {
            let mut args = vec!["checkout".into(), base.to_string(), "--".into()];
            args.extend(paths.iter().cloned());
            let resp = git_run(proc, repo_root, args)?;
            Ok(StepOutcome {
                exit_code: resp.exit_code,
                detail: non_empty(resp.stderr_str()),
            })
        }
        MergeStep::Regenerate { command, paths } => {
            let words = split_shell_words(command)?;
            let Some((program, cmd_args)) = words.split_first() else {
                return Err(RepoToolError::Config(
                    "empty generator command in Regenerate step".into(),
                ));
            };
            let mut gen_req = RepoProcRequest::captured(program, cmd_args.to_vec());
            gen_req.cwd = Some(repo_root.to_path_buf());
            let gen_resp = proc.execute(gen_req)?;
            if gen_resp.exit_code != 0 {
                return Ok(StepOutcome {
                    exit_code: gen_resp.exit_code,
                    detail: non_empty(gen_resp.stderr_str()),
                });
            }
            let mut add_args = vec!["add".into(), "--".into()];
            add_args.extend(paths.iter().cloned());
            let add_resp = git_run(proc, repo_root, add_args)?;
            Ok(StepOutcome {
                exit_code: add_resp.exit_code,
                detail: non_empty(add_resp.stderr_str()),
            })
        }
        MergeStep::Reconcile { manual_paths, .. } => {
            let mut diff_args = vec![
                "diff".into(),
                "--quiet".into(),
                base.to_string(),
                "--".into(),
            ];
            diff_args.extend(manual_paths.iter().cloned());
            let resp = git_run(proc, repo_root, diff_args)?;
            Ok(StepOutcome {
                exit_code: resp.exit_code,
                detail: if resp.exit_code == 0 {
                    Some("manual edits verified preserved against base".into())
                } else {
                    Some("manual edits diverged from base during reconciliation".into())
                },
            })
        }
    }
}

fn git_run<P>(proc: &P, cwd: &Path, args: Vec<String>) -> Result<RepoProcResponse, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let mut req = RepoProcRequest::captured("git", args);
    req.cwd = Some(cwd.to_path_buf());
    proc.execute(req)
}

fn non_empty(text: String) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conflict_scan::{ConflictAction, ConflictEvidence};

    fn base_ctx(conflicts: Vec<ClassifiedConflict>, verdict: ScanVerdict) -> ConflictContext {
        ConflictContext {
            base: "main".into(),
            candidate: "feature/agy".into(),
            merge_base: "0".repeat(40),
            verdict,
            conflicts,
        }
    }

    fn human_ev() -> HumanEditEvidence {
        HumanEditEvidence {
            commit: "b".repeat(40),
            author: "Leonardo Rocha".into(),
            email: "leo@homelab".into(),
            subject: "Manual policy edit".into(),
        }
    }

    #[test]
    fn clean_context_builds_empty_plan() {
        let ctx = base_ctx(Vec::new(), ScanVerdict::Clean);
        let plan = build_merge_plan(&ctx, None).unwrap();
        assert!(plan.steps.is_empty());
        assert!(!plan.is_escalation());
    }

    #[test]
    fn generated_only_builds_regenerate_step() {
        let ctx = base_ctx(
            vec![ClassifiedConflict {
                path: "src/rust/forge-ide-web/assets/app.js".into(),
                class: ConflictClass::Generated,
                action: ConflictAction::RegenerateNeverHandMerge,
                evidence: ConflictEvidence {
                    owning_task: None,
                    generator: Some("forge-repo ui build".into()),
                    last_human_edit: None,
                    reason: "generated".into(),
                },
            }],
            ScanVerdict::MechanicallyResolvable,
        );
        let plan = build_merge_plan(&ctx, None).unwrap();
        assert_eq!(plan.steps.len(), 1);
        assert!(matches!(
            &plan.steps[0],
            MergeStep::Regenerate { command, paths }
            if command == "forge-repo ui build" && paths == &["src/rust/forge-ide-web/assets/app.js"]
        ));
    }

    #[test]
    fn manual_change_preserves_by_default_and_reconciles_on_ci_signal() {
        let ctx = base_ctx(
            vec![ClassifiedConflict {
                path: "src/rust/forge-work/src/policy.rs".into(),
                class: ConflictClass::ManualChange,
                action: ConflictAction::Preserve,
                evidence: ConflictEvidence {
                    owning_task: None,
                    generator: None,
                    last_human_edit: Some(human_ev()),
                    reason: "manual edit".into(),
                },
            }],
            ScanVerdict::MechanicallyResolvable,
        );

        let default_plan = build_merge_plan(&ctx, None).unwrap();
        assert_eq!(default_plan.steps.len(), 1);
        assert!(matches!(
            default_plan.steps[0],
            MergeStep::PreserveManual { .. }
        ));

        let reconcile_plan =
            build_merge_plan(&ctx, Some(CiReconciliationSignal::ReconciliationNeeded)).unwrap();
        assert_eq!(reconcile_plan.steps.len(), 2);
        assert!(matches!(
            reconcile_plan.steps[0],
            MergeStep::PreserveManual { .. }
        ));
        assert!(matches!(
            reconcile_plan.steps[1],
            MergeStep::Reconcile { .. }
        ));
    }

    #[test]
    fn mixed_task_owned_and_generated_preserves_order() {
        let ctx = base_ctx(
            vec![
                ClassifiedConflict {
                    path: "src/rust/forge-ide-web/assets/app.js".into(),
                    class: ConflictClass::Generated,
                    action: ConflictAction::RegenerateNeverHandMerge,
                    evidence: ConflictEvidence {
                        owning_task: None,
                        generator: Some("forge-repo ui build".into()),
                        last_human_edit: None,
                        reason: "generated".into(),
                    },
                },
                ClassifiedConflict {
                    path: "src/rust/forge-work/src/owned.rs".into(),
                    class: ConflictClass::TaskOwned,
                    action: ConflictAction::ReplayTask,
                    evidence: ConflictEvidence {
                        owning_task: Some("task-1".into()),
                        generator: None,
                        last_human_edit: None,
                        reason: "owned".into(),
                    },
                },
            ],
            ScanVerdict::MechanicallyResolvable,
        );
        let plan = build_merge_plan(&ctx, None).unwrap();
        assert_eq!(plan.steps.len(), 2);
        assert!(matches!(plan.steps[0], MergeStep::Rebase { .. }));
        assert!(matches!(plan.steps[1], MergeStep::Regenerate { .. }));
    }

    #[test]
    fn shared_semantic_emits_sole_escalation_step_with_zero_mutations() {
        let ctx = base_ctx(
            vec![
                ClassifiedConflict {
                    path: "src/rust/forge-ide-web/assets/app.js".into(),
                    class: ConflictClass::Generated,
                    action: ConflictAction::RegenerateNeverHandMerge,
                    evidence: ConflictEvidence {
                        owning_task: None,
                        generator: Some("forge-repo ui build".into()),
                        last_human_edit: None,
                        reason: "generated".into(),
                    },
                },
                ClassifiedConflict {
                    path: "src/rust/forge-work/src/router.rs".into(),
                    class: ConflictClass::SharedSemantic,
                    action: ConflictAction::EscalateAsDecision,
                    evidence: ConflictEvidence {
                        owning_task: None,
                        generator: None,
                        last_human_edit: None,
                        reason: "semantic collision".into(),
                    },
                },
            ],
            ScanVerdict::NeedsJudgment,
        );
        let plan = build_merge_plan(&ctx, None).unwrap();
        assert!(plan.is_escalation());
        assert_eq!(plan.steps.len(), 1);
        assert!(matches!(
            &plan.steps[0],
            MergeStep::EscalateAsDecision { conflicts } if conflicts.len() == 1
        ));
    }

    #[test]
    fn merge_plan_validate_forbids_mutating_step_after_escalation_and_contradictions() {
        let bad_escalate = MergePlan {
            base: "main".into(),
            candidate: "feature/x".into(),
            merge_base: "0".repeat(40),
            scan_verdict: ScanVerdict::NeedsJudgment,
            ci_signal: None,
            steps: vec![
                MergeStep::EscalateAsDecision {
                    conflicts: vec![ClassifiedConflict {
                        path: "a.rs".into(),
                        class: ConflictClass::SharedSemantic,
                        action: ConflictAction::EscalateAsDecision,
                        evidence: ConflictEvidence {
                            owning_task: None,
                            generator: None,
                            last_human_edit: None,
                            reason: "conflict".into(),
                        },
                    }],
                },
                MergeStep::Regenerate {
                    command: "forge-repo ui build".into(),
                    paths: vec!["b.js".into()],
                },
            ],
        };
        assert!(matches!(
            bad_escalate.validate(),
            Err(RepoToolError::Violation(_))
        ));

        let contradictory = MergePlan {
            base: "main".into(),
            candidate: "feature/x".into(),
            merge_base: "0".repeat(40),
            scan_verdict: ScanVerdict::MechanicallyResolvable,
            ci_signal: None,
            steps: vec![
                MergeStep::PreserveManual {
                    paths: vec!["same.rs".into()],
                    evidence: vec![human_ev()],
                },
                MergeStep::Regenerate {
                    command: "forge-repo ui build".into(),
                    paths: vec!["same.rs".into()],
                },
            ],
        };
        assert!(matches!(
            contradictory.validate(),
            Err(RepoToolError::Violation(_))
        ));
    }

    #[test]
    fn exit_codes_match_addendum_contract() {
        let plan = MergePlan {
            base: "main".into(),
            candidate: "feature/x".into(),
            merge_base: "0".repeat(40),
            scan_verdict: ScanVerdict::Clean,
            ci_signal: None,
            steps: Vec::new(),
        };
        let mk = |status| MergeOrchestrateReport {
            status,
            plan: plan.clone(),
            executed_steps: Vec::new(),
            decision: None,
            reexpressed_context: None,
            refusal: None,
        };
        assert_eq!(mk(MergeOrchestrateStatus::Clean).exit_code(), 0);
        assert_eq!(mk(MergeOrchestrateStatus::Completed).exit_code(), 0);
        assert_eq!(mk(MergeOrchestrateStatus::Reconciled).exit_code(), 0);
        assert_eq!(mk(MergeOrchestrateStatus::Refused).exit_code(), 2);
        assert_eq!(mk(MergeOrchestrateStatus::NeedsDecision).exit_code(), 3);
        assert_eq!(mk(MergeOrchestrateStatus::StoppedDiverged).exit_code(), 4);
    }
}
