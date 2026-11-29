//! Audited, worktree-isolated pin refresh (`forge-repo pin-refresh`).
//!
//! Follows Leonardo's governing Generation-2 decisions:
//! - `PinRefreshInput` is validated purely before any runtime I/O.
//! - Gates are always caller-supplied; an empty gate list is the `gates-required` refusal.
//! - At most one refresh per generation (`generation_count >= 1` -> `generation-limit-exceeded`).
//! - Never rebases in place: executes `git rebase --onto` inside an isolated temporary
//!   worktree, checks `actual_tree == expected_tree` (from read-only `git merge-tree --write-tree`),
//!   runs every gate inside that worktree capturing exact exit codes, and updates `<candidate>`
//!   ref **exactly once** via compare-and-swap `git update-ref` only after all checks pass.
//! - Every refusal path discards the temporary worktree and never touches the caller's checkout
//!   or `<candidate>` ref.
//! - Emits `PinRefreshReport` / `PinRefreshAuditRecord` JSON to stdout for the caller to append
//!   to `coding_events`; never writes the event stream itself.

use crate::error::RepoToolError;
use crate::pin_check::{
    evaluate_pin_context, validate_git_ref, validate_git_sha, validate_sha256, MainTipSource,
    PinContext, PinVerdict,
};
use crate::ports::{RepoFsRequest, RepoFsResponse, RepoProcRequest, RepoProcResponse};
use forge_core::io_client::IoClient;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Caller-supplied actor identity recorded in the audit payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinRefreshActor {
    pub kind: String,
    pub id: String,
}

impl PinRefreshActor {
    pub fn new(kind: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
        }
    }

    pub fn validate(&self) -> Result<(), RepoToolError> {
        if self.kind.trim().is_empty() || self.id.trim().is_empty() {
            return Err(RepoToolError::Config(
                "actor.kind and actor.id must be non-empty".into(),
            ));
        }
        Ok(())
    }
}

/// Caller-supplied verification gate executed after the content-preserving rebase.
/// No shell interpolation: executed directly as `program` + `args`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateSpec {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
}

impl GateSpec {
    pub fn new(name: impl Into<String>, program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            name: name.into(),
            program: program.into(),
            args,
        }
    }

    pub fn validate(&self) -> Result<(), RepoToolError> {
        if self.name.trim().is_empty() || self.program.trim().is_empty() {
            return Err(RepoToolError::Config(
                "gate name and program must be non-empty".into(),
            ));
        }
        Ok(())
    }
}

/// Captured direct exit-code evidence for one executed gate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateEvidence {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    pub exit_code: i32,
    pub passed: bool,
}

/// Structured refusal reasons for `forge-repo pin-refresh`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PinRefreshRefusal {
    GenerationLimitExceeded,
    GatesRequired,
    DirtyTree,
    AlreadyCurrent,
    NonContentPreservingRebase,
    RebaseFailed,
    GateFailed,
}

impl PinRefreshRefusal {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::GenerationLimitExceeded => "generation-limit-exceeded",
            Self::GatesRequired => "gates-required",
            Self::DirtyTree => "dirty-tree",
            Self::AlreadyCurrent => "already-current",
            Self::NonContentPreservingRebase => "non-content-preserving-rebase",
            Self::RebaseFailed => "rebase-failed",
            Self::GateFailed => "gate-failed",
        }
    }
}

/// Top-level status of `PinRefreshReport`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PinRefreshStatus {
    Refreshed,
    Refused,
}

/// Candidate commit & tree-identity proof inside `PinRefreshAuditRecord`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAudit {
    #[serde(rename = "ref")]
    pub ref_name: String,
    pub old_commit: String,
    pub new_commit: String,
    pub expected_tree: String,
    pub actual_tree: String,
    pub content_preserved: bool,
}

/// Emitted audit record JSON for the caller to append to `coding_events`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinRefreshAuditRecord {
    pub schema_version: u32,
    pub event_kind: String,
    pub stage: String,
    pub actor: PinRefreshActor,
    pub old_base: String,
    pub new_base: String,
    pub old_policy_digest: String,
    pub new_policy_digest: String,
    pub generation_count: u32,
    pub candidate: CandidateAudit,
    pub gate_evidence: Vec<GateEvidence>,
}

/// JSON report returned by `RepoToolsService::pin_refresh` and `forge-repo pin-refresh`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinRefreshReport {
    pub status: PinRefreshStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_record: Option<PinRefreshAuditRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refusal: Option<PinRefreshRefusal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub underlying_error: Option<String>,
    pub gate_evidence: Vec<GateEvidence>,
}

impl PinRefreshReport {
    fn refused(
        refusal: PinRefreshRefusal,
        detail: impl Into<String>,
        gate_evidence: Vec<GateEvidence>,
    ) -> Self {
        Self {
            status: PinRefreshStatus::Refused,
            audit_record: None,
            refusal: Some(refusal),
            detail: Some(detail.into()),
            underlying_error: None,
            gate_evidence,
        }
    }

    fn refused_with_error(
        refusal: PinRefreshRefusal,
        detail: impl Into<String>,
        underlying_error: impl Into<String>,
        gate_evidence: Vec<GateEvidence>,
    ) -> Self {
        Self {
            status: PinRefreshStatus::Refused,
            audit_record: None,
            refusal: Some(refusal),
            detail: Some(detail.into()),
            underlying_error: Some(underlying_error.into()),
            gate_evidence,
        }
    }

    /// Exit code per Leonardo's governing addendum: `0` on refresh, `2` on refusal.
    pub fn exit_code(&self) -> i32 {
        match self.status {
            PinRefreshStatus::Refreshed => 0,
            PinRefreshStatus::Refused => 2,
        }
    }
}

/// Expressed, validated input context for `forge-repo pin-refresh`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinRefreshInput {
    pub task_base_revision: String,
    pub main_tip: MainTipSource,
    pub candidate: String,
    pub workflow_policy_digest: String,
    pub recipe_policy_digest: String,
    pub generation_count: u32,
    pub actor: PinRefreshActor,
    pub gates: Vec<GateSpec>,
}

impl PinRefreshInput {
    /// Validate syntax/shape of all fields purely before any runtime I/O.
    /// Note: `generation_count >= 1` and `gates.is_empty()` are structured
    /// business refusals checked by `check_pure_refusals()` (still pre-I/O)
    /// so callers receive a structured JSON refusal with exit code 2.
    pub fn validate_syntax(&self) -> Result<(), RepoToolError> {
        validate_git_sha("task_base_revision", &self.task_base_revision)?;
        match &self.main_tip {
            MainTipSource::Explicit { sha } => validate_git_sha("main_tip", sha)?,
            MainTipSource::GitRef { reference } => validate_git_ref("main_ref", reference)?,
        }
        validate_git_ref("candidate", &self.candidate)?;
        validate_sha256("workflow_policy_digest", &self.workflow_policy_digest)?;
        validate_sha256("recipe_policy_digest", &self.recipe_policy_digest)?;
        self.actor.validate()?;
        for gate in &self.gates {
            gate.validate()?;
        }
        Ok(())
    }

    /// Pure pre-I/O refusal check enforcing single-refresh-per-generation and
    /// mandatory caller-supplied gates.
    pub fn check_pure_refusals(&self) -> Option<(PinRefreshRefusal, String)> {
        if self.generation_count >= 1 {
            return Some((
                PinRefreshRefusal::GenerationLimitExceeded,
                format!(
                    "generation_count is {}; at most one refresh is allowed per generation",
                    self.generation_count
                ),
            ));
        }
        if self.gates.is_empty() {
            return Some((
                PinRefreshRefusal::GatesRequired,
                "at least one caller-supplied verification gate is required".into(),
            ));
        }
        None
    }

    /// Strict full validation combining syntax and pure preconditions (for callers
    /// that want a single `Result<(), RepoToolError>` check).
    pub fn validate(&self) -> Result<(), RepoToolError> {
        self.validate_syntax()?;
        if let Some((refusal, detail)) = self.check_pure_refusals() {
            return Err(RepoToolError::Violation(format!(
                "{}: {detail}",
                refusal.as_str()
            )));
        }
        Ok(())
    }
}

/// Execute `forge-repo pin-refresh` strictly over injected `IoClient` ports.
///
/// Rebase and gates run inside an isolated temporary worktree; the candidate ref
/// updates via `git update-ref <ref> <new_commit> <old_commit>` ONLY after
/// `actual_tree == expected_tree` AND all gates exit 0. Every refusal discards
/// the temporary worktree and never touches the caller's checkout or ref.
pub fn run_pin_refresh<F, P>(
    fs: &F,
    proc: &P,
    repo_root: &Path,
    input: &PinRefreshInput,
) -> Result<PinRefreshReport, RepoToolError>
where
    F: IoClient<Request = RepoFsRequest, Response = RepoFsResponse, Error = RepoToolError>,
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    // 1. Pure pre-I/O syntax & refusal validation (0 fs calls, 0 proc calls).
    input.validate_syntax()?;
    if let Some((refusal, detail)) = input.check_pure_refusals() {
        return Ok(PinRefreshReport::refused(refusal, detail, Vec::new()));
    }

    // 2. Dirty-tree precondition on the caller's checkout.
    let status = git_run(proc, repo_root, vec!["status".into(), "--porcelain".into()])?;
    if status.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git status --porcelain failed: {}",
            status.stderr_str().trim()
        )));
    }
    if !status.stdout_str().trim().is_empty() {
        return Ok(PinRefreshReport::refused(
            PinRefreshRefusal::DirtyTree,
            "working tree is dirty; clean or stash changes before refreshing pins",
            Vec::new(),
        ));
    }

    // 3. Resolve new_base and old_candidate read-only.
    let new_base = match &input.main_tip {
        MainTipSource::Explicit { sha } => sha.clone(),
        MainTipSource::GitRef { reference } => resolve_commit(proc, repo_root, reference)?,
    };
    let old_candidate = resolve_commit(proc, repo_root, &input.candidate)?;

    // 4. Evaluate pin freshness via gen-1 pure logic.
    let pin_ctx = PinContext::new(
        input.task_base_revision.clone(),
        new_base.clone(),
        input.workflow_policy_digest.clone(),
        input.recipe_policy_digest.clone(),
        input.generation_count,
    )?;
    let pin_report = evaluate_pin_context(&pin_ctx)?;
    if pin_report.verdict == PinVerdict::Current {
        return Ok(PinRefreshReport::refused(
            PinRefreshRefusal::AlreadyCurrent,
            "base revision and policy digest are already current",
            Vec::new(),
        ));
    }

    // 5. Read-only expected tree via `git merge-tree --write-tree <new_base> <old_candidate>`.
    let mt = git_run(
        proc,
        repo_root,
        vec![
            "merge-tree".into(),
            "--write-tree".into(),
            new_base.clone(),
            old_candidate.clone(),
        ],
    )?;
    if mt.exit_code != 0 {
        return Ok(PinRefreshReport::refused(
            PinRefreshRefusal::NonContentPreservingRebase,
            format!(
                "merge-tree detected conflicts between {new_base} and {old_candidate}; enter conflict reconciliation instead of pin-refresh"
            ),
            Vec::new(),
        ));
    }
    let expected_tree = mt
        .stdout_str()
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    validate_git_sha("expected_tree", &expected_tree)?;

    // 6. Reserve an isolated temporary directory outside repo_root and attach a detached worktree.
    let temp_parent = std::env::temp_dir();
    let wt_parent = match fs.execute(RepoFsRequest::CreateTempDir {
        parent: temp_parent,
        prefix: "forge-pin-refresh-".into(),
    })? {
        RepoFsResponse::Path(p) => p,
        _ => {
            return Err(RepoToolError::Io(
                "unexpected CreateTempDir response while reserving isolated worktree".into(),
            ));
        }
    };
    let wt_path = wt_parent.join("worktree");
    let wt_str = wt_path.to_string_lossy().into_owned();

    let add = git_run(
        proc,
        repo_root,
        vec![
            "worktree".into(),
            "add".into(),
            "--detach".into(),
            wt_str.clone(),
            old_candidate.clone(),
        ],
    )?;
    if add.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git worktree add failed: {}",
            add.stderr_str().trim()
        )));
    }

    // Everything from here on MUST remove the isolated worktree on every exit path.
    let outcome = execute_in_worktree(
        proc,
        repo_root,
        &wt_path,
        input,
        &new_base,
        &old_candidate,
        &expected_tree,
    );

    // Best-effort cleanup of the isolated worktree regardless of success/refusal/error.
    let _ = git_run(
        proc,
        repo_root,
        vec!["worktree".into(), "remove".into(), "--force".into(), wt_str],
    );

    outcome
}

fn execute_in_worktree<P>(
    proc: &P,
    repo_root: &Path,
    wt_path: &Path,
    input: &PinRefreshInput,
    new_base: &str,
    old_candidate: &str,
    expected_tree: &str,
) -> Result<PinRefreshReport, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    // 7. Rebase detached HEAD inside isolated worktree onto new_base.
    let rebase = git_run(
        proc,
        wt_path,
        vec![
            "rebase".into(),
            "--onto".into(),
            new_base.to_string(),
            input.task_base_revision.clone(),
            "HEAD".into(),
        ],
    )?;
    if rebase.exit_code != 0 {
        let stderr = rebase.stderr_str();
        let trimmed = stderr.trim();
        let underlying = if trimmed.is_empty() {
            format!("git rebase exited with {}", rebase.exit_code)
        } else {
            format!("git rebase exited with {}: {trimmed}", rebase.exit_code)
        };
        return Ok(PinRefreshReport::refused_with_error(
            PinRefreshRefusal::RebaseFailed,
            format!(
                "isolated worktree rebase failed to run (exit {}); candidate ref untouched: {underlying}",
                rebase.exit_code
            ),
            underlying,
            Vec::new(),
        ));
    }

    let new_commit = resolve_commit(proc, wt_path, "HEAD")?;
    let actual_tree = resolve_tree(proc, wt_path, "HEAD")?;
    if actual_tree != expected_tree {
        return Ok(PinRefreshReport::refused(
            PinRefreshRefusal::NonContentPreservingRebase,
            format!(
                "rebased tree {actual_tree} differs from expected merge-tree {expected_tree}; candidate ref untouched"
            ),
            Vec::new(),
        ));
    }

    // 8. Run every caller-supplied gate inside the isolated worktree, capturing exit codes directly.
    let mut gate_evidence = Vec::with_capacity(input.gates.len());
    let mut any_failed = false;
    for gate in &input.gates {
        let mut req = RepoProcRequest::captured(&gate.program, gate.args.clone());
        req.cwd = Some(wt_path.to_path_buf());
        let resp = proc.execute(req)?;
        let passed = resp.exit_code == 0;
        if !passed {
            any_failed = true;
        }
        gate_evidence.push(GateEvidence {
            name: gate.name.clone(),
            program: gate.program.clone(),
            args: gate.args.clone(),
            exit_code: resp.exit_code,
            passed,
        });
        if !passed {
            break;
        }
    }
    if any_failed {
        return Ok(PinRefreshReport::refused(
            PinRefreshRefusal::GateFailed,
            "one or more verification gates exited non-zero; candidate ref untouched",
            gate_evidence,
        ));
    }

    // 9. Atomic single compare-and-swap update of the candidate ref (ONLY after tree check + all gates pass).
    let full_ref = normalize_branch_ref(&input.candidate);
    let update = git_run(
        proc,
        repo_root,
        vec![
            "update-ref".into(),
            full_ref,
            new_commit.clone(),
            old_candidate.to_string(),
        ],
    )?;
    if update.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git update-ref failed for `{}`: {}",
            input.candidate,
            update.stderr_str().trim()
        )));
    }

    let audit = PinRefreshAuditRecord {
        schema_version: 1,
        event_kind: "checkpoint".into(),
        stage: "pin_refreshed".into(),
        actor: input.actor.clone(),
        old_base: input.task_base_revision.clone(),
        new_base: new_base.to_string(),
        old_policy_digest: input.recipe_policy_digest.clone(),
        new_policy_digest: input.workflow_policy_digest.clone(),
        generation_count: input.generation_count + 1,
        candidate: CandidateAudit {
            ref_name: input.candidate.clone(),
            old_commit: old_candidate.to_string(),
            new_commit,
            expected_tree: expected_tree.to_string(),
            actual_tree,
            content_preserved: true,
        },
        gate_evidence: gate_evidence.clone(),
    };

    Ok(PinRefreshReport {
        status: PinRefreshStatus::Refreshed,
        audit_record: Some(audit),
        refusal: None,
        detail: None,
        underlying_error: None,
        gate_evidence,
    })
}

fn normalize_branch_ref(candidate: &str) -> String {
    if candidate.starts_with("refs/") {
        candidate.to_string()
    } else {
        format!("refs/heads/{candidate}")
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

fn resolve_commit<P>(proc: &P, cwd: &Path, reference: &str) -> Result<String, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let resp = git_run(
        proc,
        cwd,
        vec![
            "rev-parse".into(),
            "--verify".into(),
            "--quiet".into(),
            format!("{reference}^{{commit}}"),
        ],
    )?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git rev-parse failed for commit `{reference}`: {}",
            resp.stderr_str().trim()
        )));
    }
    let sha = resp.stdout_str().trim().to_string();
    validate_git_sha("resolved commit", &sha)?;
    Ok(sha)
}

fn resolve_tree<P>(proc: &P, cwd: &Path, reference: &str) -> Result<String, RepoToolError>
where
    P: IoClient<Request = RepoProcRequest, Response = RepoProcResponse, Error = RepoToolError>,
{
    let resp = git_run(
        proc,
        cwd,
        vec![
            "rev-parse".into(),
            "--verify".into(),
            "--quiet".into(),
            format!("{reference}^{{tree}}"),
        ],
    )?;
    if resp.exit_code != 0 {
        return Err(RepoToolError::Process(format!(
            "git rev-parse failed for tree `{reference}`: {}",
            resp.stderr_str().trim()
        )));
    }
    let sha = resp.stdout_str().trim().to_string();
    validate_git_sha("resolved tree", &sha)?;
    Ok(sha)
}

/// Ensure path helper stays used cleanly on all builds.
#[allow(dead_code)]
fn _unused_path_marker(_: &PathBuf) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(ch: char) -> String {
        std::iter::repeat_n(ch, 40).collect()
    }

    fn digest(ch: char) -> String {
        std::iter::repeat_n(ch, 64).collect()
    }

    fn valid_input() -> PinRefreshInput {
        PinRefreshInput {
            task_base_revision: sha('a'),
            main_tip: MainTipSource::Explicit { sha: sha('b') },
            candidate: "feature/agy".into(),
            workflow_policy_digest: digest('2'),
            recipe_policy_digest: digest('1'),
            generation_count: 0,
            actor: PinRefreshActor::new("operator", "leonardo"),
            gates: vec![GateSpec::new(
                "repo-tests",
                "cargo",
                vec!["test".into(), "-p".into(), "forge-repo-tools".into()],
            )],
        }
    }

    #[test]
    fn pure_validation_rejects_bad_shas_refs_actor_and_gates() {
        let mut bad_sha = valid_input();
        bad_sha.task_base_revision = "not-a-sha".into();
        assert!(matches!(
            bad_sha.validate_syntax(),
            Err(RepoToolError::Config(_))
        ));

        let mut bad_ref = valid_input();
        bad_ref.candidate = "--evil".into();
        assert!(matches!(
            bad_ref.validate_syntax(),
            Err(RepoToolError::Config(_))
        ));

        let mut bad_actor = valid_input();
        bad_actor.actor.id = "  ".into();
        assert!(matches!(
            bad_actor.validate_syntax(),
            Err(RepoToolError::Config(_))
        ));

        let mut bad_gate = valid_input();
        bad_gate.gates[0].program = "".into();
        assert!(matches!(
            bad_gate.validate_syntax(),
            Err(RepoToolError::Config(_))
        ));
    }

    #[test]
    fn pure_refusals_catch_generation_limit_and_empty_gates() {
        let mut gen1 = valid_input();
        gen1.generation_count = 1;
        assert_eq!(
            gen1.check_pure_refusals().map(|(r, _)| r),
            Some(PinRefreshRefusal::GenerationLimitExceeded)
        );
        assert!(matches!(gen1.validate(), Err(RepoToolError::Violation(_))));

        let mut no_gates = valid_input();
        no_gates.gates.clear();
        assert_eq!(
            no_gates.check_pure_refusals().map(|(r, _)| r),
            Some(PinRefreshRefusal::GatesRequired)
        );
        assert!(matches!(
            no_gates.validate(),
            Err(RepoToolError::Violation(_))
        ));
    }

    #[test]
    fn audit_record_json_round_trip_matches_exact_contract() {
        let record = PinRefreshAuditRecord {
            schema_version: 1,
            event_kind: "checkpoint".into(),
            stage: "pin_refreshed".into(),
            actor: PinRefreshActor::new("operator", "leonardo"),
            old_base: sha('a'),
            new_base: sha('b'),
            old_policy_digest: digest('1'),
            new_policy_digest: digest('2'),
            generation_count: 1,
            candidate: CandidateAudit {
                ref_name: "feature/task-42".into(),
                old_commit: sha('c'),
                new_commit: sha('d'),
                expected_tree: sha('e'),
                actual_tree: sha('e'),
                content_preserved: true,
            },
            gate_evidence: vec![GateEvidence {
                name: "workspace-tests".into(),
                program: "cargo".into(),
                args: vec!["test".into()],
                exit_code: 0,
                passed: true,
            }],
        };

        let val = serde_json::to_value(&record).unwrap();
        assert_eq!(val["schema_version"], 1);
        assert_eq!(val["event_kind"], "checkpoint");
        assert_eq!(val["stage"], "pin_refreshed");
        assert_eq!(val["actor"]["kind"], "operator");
        assert_eq!(val["actor"]["id"], "leonardo");
        assert_eq!(val["old_base"], sha('a'));
        assert_eq!(val["new_base"], sha('b'));
        assert_eq!(val["old_policy_digest"], digest('1'));
        assert_eq!(val["new_policy_digest"], digest('2'));
        assert_eq!(val["generation_count"], 1);
        assert_eq!(val["candidate"]["ref"], "feature/task-42");
        assert_eq!(val["candidate"]["old_commit"], sha('c'));
        assert_eq!(val["candidate"]["new_commit"], sha('d'));
        assert_eq!(val["candidate"]["expected_tree"], sha('e'));
        assert_eq!(val["candidate"]["actual_tree"], sha('e'));
        assert_eq!(val["candidate"]["content_preserved"], true);
        assert_eq!(val["gate_evidence"][0]["exit_code"], 0);
        assert_eq!(val["gate_evidence"][0]["passed"], true);

        let round_trip: PinRefreshAuditRecord = serde_json::from_value(val).unwrap();
        assert_eq!(round_trip, record);
    }

    #[test]
    fn report_exit_codes_match_addendum() {
        let refused = PinRefreshReport::refused(
            PinRefreshRefusal::GatesRequired,
            "gates required",
            Vec::new(),
        );
        assert_eq!(refused.exit_code(), 2);
        let val = serde_json::to_value(&refused).unwrap();
        assert_eq!(val["status"], "refused");
        assert_eq!(val["refusal"], "gates-required");

        let rebase_failed = PinRefreshReport::refused_with_error(
            PinRefreshRefusal::RebaseFailed,
            "isolated worktree rebase failed to run (exit 128); candidate ref untouched",
            "git rebase exited with 128: fatal: empty ident name not allowed",
            Vec::new(),
        );
        assert_eq!(rebase_failed.exit_code(), 2);
        let rf_val = serde_json::to_value(&rebase_failed).unwrap();
        assert_eq!(rf_val["status"], "refused");
        assert_eq!(rf_val["refusal"], "rebase-failed");
        assert!(rf_val.get("audit_record").is_none());
        assert_eq!(
            rf_val["underlying_error"],
            "git rebase exited with 128: fatal: empty ident name not allowed"
        );
        let round_trip: PinRefreshReport = serde_json::from_value(rf_val).unwrap();
        assert_eq!(round_trip, rebase_failed);
    }
}
