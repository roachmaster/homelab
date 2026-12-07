//! Component tests for Generation-2 `forge-repo pin-refresh` and
//! `forge-repo merge-orchestrate`:
//! - Wired through `forge_repo_tools::boot::register_with` + injected `IoClient`
//!   doubles (FS + FIFO process double) AND real disposable Git repo tests
//!   proving Leonardo's Decision 4 isolated worktree mechanics (zero trace on
//!   refusals, single compare-and-swap ref update on success).
//! - Verifies exact Addendum exit codes (0 success, 2 refusal, 3 needs-decision,
//!   4 stopped-diverged) and stdout JSON output on the compiled `forge-repo` CLI.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_repo_tools::boot::memory::MemoryQaDriver;
use forge_repo_tools::boot::{register, register_with, Config};
use forge_repo_tools::{
    CiReconciliationSignal, ClassifiedConflict, ConflictAction, ConflictClass, ConflictContext,
    ConflictEvidence, ConflictScanInput, GateSpec, HumanEditEvidence, MainTipSource,
    MergeOrchestrateInput, MergeOrchestrateStatus, MergeStep, PinRefreshActor, PinRefreshInput,
    PinRefreshRefusal, PinRefreshStatus, QaDriverOutcome, QaDriverRequest, RepoFsRequest,
    RepoFsResponse, RepoProcRequest, RepoProcResponse, RepoToolError, ScanVerdict,
};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct RecordingFs {
    calls: Arc<Mutex<Vec<RepoFsRequest>>>,
}

impl RecordingFs {
    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl IoClient for RecordingFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.lock().unwrap().push(request.clone());
        match request {
            RepoFsRequest::CreateTempDir { parent, prefix } => Ok(RepoFsResponse::Path(
                parent.join(format!("{prefix}virtual")),
            )),
            _ => Ok(RepoFsResponse::Unit),
        }
    }
}

#[derive(Clone, Default)]
struct ScriptedProc {
    responses: Arc<Mutex<VecDeque<Result<RepoProcResponse, RepoToolError>>>>,
    calls: Arc<Mutex<Vec<RepoProcRequest>>>,
}

impl ScriptedProc {
    fn push(&self, exit_code: i32, stdout: &str, stderr: &str) {
        self.responses
            .lock()
            .unwrap()
            .push_back(Ok(RepoProcResponse {
                exit_code,
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            }));
    }

    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    fn calls(&self) -> Vec<RepoProcRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl IoClient for ScriptedProc {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.lock().unwrap().push(request);
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Ok(RepoProcResponse {
                    exit_code: 0,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
            })
    }
}

#[derive(Clone, Copy, Default)]
struct StubQa;

impl IoClient for StubQa {
    type Request = QaDriverRequest;
    type Response = QaDriverOutcome;
    type Error = RepoToolError;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(QaDriverOutcome::Passed)
    }
}

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 40).collect()
}

fn digest(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

fn build_service(
    fs: RecordingFs,
    proc: ScriptedProc,
) -> forge_repo_tools::RepoToolsService<RecordingFs, ScriptedProc> {
    let group = register_with(Config::for_repo_root("/virtual/repo"), fs, proc, StubQa).unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    factories.service.create().unwrap()
}

fn sample_pin_refresh_input() -> PinRefreshInput {
    PinRefreshInput {
        task_base_revision: sha('a'),
        main_tip: MainTipSource::Explicit { sha: sha('b') },
        candidate: "feature/agy".into(),
        workflow_policy_digest: digest('2'),
        recipe_policy_digest: digest('1'),
        generation_count: 0,
        actor: PinRefreshActor::new("operator", "leonardo"),
        gates: vec![GateSpec::new(
            "unit-tests",
            "cargo",
            vec!["test".into(), "-p".into(), "forge-repo-tools".into()],
        )],
    }
}

#[test]
fn pin_refresh_pre_io_refusals_make_zero_port_calls() {
    let fs = RecordingFs::default();
    let proc = ScriptedProc::default();
    let svc = build_service(fs.clone(), proc.clone());

    let mut gen1 = sample_pin_refresh_input();
    gen1.generation_count = 1;
    let r1 = svc.pin_refresh(&gen1).unwrap();
    assert_eq!(r1.status, PinRefreshStatus::Refused);
    assert_eq!(r1.refusal, Some(PinRefreshRefusal::GenerationLimitExceeded));
    assert_eq!(r1.exit_code(), 2);
    assert_eq!(proc.call_count(), 0);
    assert_eq!(fs.call_count(), 0);

    let mut no_gates = sample_pin_refresh_input();
    no_gates.gates.clear();
    let r2 = svc.pin_refresh(&no_gates).unwrap();
    assert_eq!(r2.status, PinRefreshStatus::Refused);
    assert_eq!(r2.refusal, Some(PinRefreshRefusal::GatesRequired));
    assert_eq!(r2.exit_code(), 2);
    assert_eq!(proc.call_count(), 0);
    assert_eq!(fs.call_count(), 0);
}

#[test]
fn pin_refresh_refuses_dirty_tree_and_already_current_with_zero_worktrees() {
    let fs = RecordingFs::default();
    let proc = ScriptedProc::default();
    let svc = build_service(fs.clone(), proc.clone());

    // Dirty tree -> refuses after git status --porcelain only.
    proc.push(0, " M src/lib.rs\n", "");
    let r_dirty = svc.pin_refresh(&sample_pin_refresh_input()).unwrap();
    assert_eq!(r_dirty.refusal, Some(PinRefreshRefusal::DirtyTree));
    assert_eq!(r_dirty.exit_code(), 2);
    assert_eq!(fs.call_count(), 0);
    assert_eq!(proc.call_count(), 1);

    // Already current -> refuses with 0 worktree/rebase/update-ref calls.
    let fs2 = RecordingFs::default();
    let proc2 = ScriptedProc::default();
    let svc2 = build_service(fs2.clone(), proc2.clone());
    proc2.push(0, "", ""); // git status --porcelain (clean)
    proc2.push(0, &format!("{}\n", sha('c')), ""); // rev-parse candidate
    let mut current_in = sample_pin_refresh_input();
    current_in.main_tip = MainTipSource::Explicit { sha: sha('a') };
    current_in.workflow_policy_digest = digest('1');
    let r_cur = svc2.pin_refresh(&current_in).unwrap();
    assert_eq!(r_cur.refusal, Some(PinRefreshRefusal::AlreadyCurrent));
    assert_eq!(r_cur.exit_code(), 2);
    assert_eq!(fs2.call_count(), 0);
    assert!(proc2.calls().iter().all(|c| !c
        .args
        .iter()
        .any(|a| a == "worktree" || a == "rebase" || a == "update-ref")));
}

#[test]
fn pin_refresh_refuses_tree_mismatch_and_gate_failure_without_updating_ref() {
    // 1. Tree mismatch inside isolated worktree -> discards worktree, 0 update-ref calls.
    let fs = RecordingFs::default();
    let proc = ScriptedProc::default();
    let svc = build_service(fs.clone(), proc.clone());

    proc.push(0, "", ""); // status --porcelain
    proc.push(0, &format!("{}\n", sha('c')), ""); // old_candidate
    proc.push(0, &format!("{}\n", sha('e')), ""); // merge-tree expected_tree
    proc.push(0, "", ""); // worktree add --detach
    proc.push(0, "", ""); // rebase --onto in worktree
    proc.push(0, &format!("{}\n", sha('d')), ""); // new_commit
    proc.push(0, &format!("{}\n", sha('f')), ""); // actual_tree != expected_tree
    proc.push(0, "", ""); // worktree remove --force

    let r_tree = svc.pin_refresh(&sample_pin_refresh_input()).unwrap();
    assert_eq!(r_tree.status, PinRefreshStatus::Refused);
    assert_eq!(
        r_tree.refusal,
        Some(PinRefreshRefusal::NonContentPreservingRebase)
    );
    assert_eq!(r_tree.exit_code(), 2);
    assert!(r_tree.audit_record.is_none());
    let calls = proc.calls();
    assert!(calls
        .iter()
        .any(|c| c.args.starts_with(&["worktree".into(), "remove".into()])));
    assert!(calls
        .iter()
        .all(|c| c.args.first().map(String::as_str) != Some("update-ref")));

    // 2. Failing gate -> captures exact exit code 101, discards worktree, 0 update-ref calls.
    let fs2 = RecordingFs::default();
    let proc2 = ScriptedProc::default();
    let svc2 = build_service(fs2, proc2.clone());

    proc2.push(0, "", ""); // status --porcelain
    proc2.push(0, &format!("{}\n", sha('c')), ""); // old_candidate
    proc2.push(0, &format!("{}\n", sha('e')), ""); // expected_tree
    proc2.push(0, "", ""); // worktree add --detach
    proc2.push(0, "", ""); // rebase --onto
    proc2.push(0, &format!("{}\n", sha('d')), ""); // new_commit
    proc2.push(0, &format!("{}\n", sha('e')), ""); // actual_tree == expected_tree
    proc2.push(101, "", "test failed"); // gate fails with 101
    proc2.push(0, "", ""); // worktree remove --force

    let r_gate = svc2.pin_refresh(&sample_pin_refresh_input()).unwrap();
    assert_eq!(r_gate.status, PinRefreshStatus::Refused);
    assert_eq!(r_gate.refusal, Some(PinRefreshRefusal::GateFailed));
    assert_eq!(r_gate.exit_code(), 2);
    assert!(r_gate.audit_record.is_none());
    assert_eq!(r_gate.gate_evidence.len(), 1);
    assert_eq!(r_gate.gate_evidence[0].exit_code, 101);
    assert!(!r_gate.gate_evidence[0].passed);
    let calls2 = proc2.calls();
    assert!(calls2
        .iter()
        .any(|c| c.args.starts_with(&["worktree".into(), "remove".into()])));
    assert!(calls2
        .iter()
        .all(|c| c.args.first().map(String::as_str) != Some("update-ref")));
}

#[test]
fn pin_refresh_happy_path_updates_ref_once_after_tree_and_gates_pass() {
    let fs = RecordingFs::default();
    let proc = ScriptedProc::default();
    let svc = build_service(fs, proc.clone());

    proc.push(0, "", ""); // status --porcelain
    proc.push(0, &format!("{}\n", sha('c')), ""); // old_candidate
    proc.push(0, &format!("{}\n", sha('e')), ""); // merge-tree expected_tree
    proc.push(0, "", ""); // worktree add --detach
    proc.push(0, "", ""); // rebase --onto in worktree
    proc.push(0, &format!("{}\n", sha('d')), ""); // new_commit
    proc.push(0, &format!("{}\n", sha('e')), ""); // actual_tree == expected_tree
    proc.push(0, "ok\n", ""); // gate exits 0
    proc.push(0, "", ""); // update-ref refs/heads/feature/agy <new> <old>
    proc.push(0, "", ""); // worktree remove --force

    let report = svc.pin_refresh(&sample_pin_refresh_input()).unwrap();
    assert_eq!(report.status, PinRefreshStatus::Refreshed);
    assert_eq!(report.exit_code(), 0);
    let audit = report.audit_record.expect("audit record emitted");
    assert_eq!(audit.old_base, sha('a'));
    assert_eq!(audit.new_base, sha('b'));
    assert_eq!(audit.old_policy_digest, digest('1'));
    assert_eq!(audit.new_policy_digest, digest('2'));
    assert_eq!(audit.generation_count, 1);
    assert_eq!(audit.candidate.old_commit, sha('c'));
    assert_eq!(audit.candidate.new_commit, sha('d'));
    assert_eq!(audit.candidate.expected_tree, sha('e'));
    assert_eq!(audit.candidate.actual_tree, sha('e'));
    assert!(audit.candidate.content_preserved);
    assert_eq!(audit.gate_evidence.len(), 1);
    assert_eq!(audit.gate_evidence[0].exit_code, 0);

    let update_calls: Vec<_> = proc
        .calls()
        .into_iter()
        .filter(|c| c.args.first().map(String::as_str) == Some("update-ref"))
        .collect();
    assert_eq!(
        update_calls.len(),
        1,
        "candidate ref must update exactly once"
    );
    assert_eq!(
        update_calls[0].args,
        vec!["update-ref", "refs/heads/feature/agy", &sha('d'), &sha('c')]
    );
}

#[test]
fn merge_orchestrate_handles_escalation_reconcile_regenerate_and_stop_on_divergence() {
    // 1. SharedSemantic fast-exits with NeedsDecision (exit 3) and ZERO mutating calls.
    let fs = RecordingFs::default();
    let proc = ScriptedProc::default();
    let svc = build_service(fs, proc.clone());

    let semantic_ctx = ConflictContext {
        base: "main".into(),
        candidate: "feature/agy".into(),
        merge_base: sha('0'),
        verdict: ScanVerdict::NeedsJudgment,
        conflicts: vec![ClassifiedConflict {
            path: "src/router.rs".into(),
            class: ConflictClass::SharedSemantic,
            action: ConflictAction::EscalateAsDecision,
            evidence: ConflictEvidence {
                owning_task: None,
                generator: None,
                last_human_edit: None,
                reason: "both sides modified routing logic".into(),
            },
        }],
    };
    let mut sem_in =
        MergeOrchestrateInput::new(ConflictScanInput::new("main", "feature/agy").unwrap()).unwrap();
    sem_in.precomputed_context = Some(semantic_ctx);
    let sem_rep = svc.merge_orchestrate(&sem_in).unwrap();
    assert_eq!(sem_rep.status, MergeOrchestrateStatus::NeedsDecision);
    assert_eq!(sem_rep.exit_code(), 3);
    assert!(sem_rep.decision.is_some());
    assert_eq!(
        proc.call_count(),
        0,
        "SharedSemantic must make 0 mutating calls"
    );

    // 2. ManualChange + CiReconciliationSignal::ReconciliationNeeded preserves base & reconciles.
    let fs2 = RecordingFs::default();
    let proc2 = ScriptedProc::default();
    let svc2 = build_service(fs2, proc2.clone());
    let manual_ctx = ConflictContext {
        base: "main".into(),
        candidate: "feature/agy".into(),
        merge_base: sha('0'),
        verdict: ScanVerdict::MechanicallyResolvable,
        conflicts: vec![ClassifiedConflict {
            path: "src/policy.rs".into(),
            class: ConflictClass::ManualChange,
            action: ConflictAction::Preserve,
            evidence: ConflictEvidence {
                owning_task: None,
                generator: None,
                last_human_edit: Some(HumanEditEvidence {
                    commit: sha('1'),
                    author: "Leonardo Rocha".into(),
                    email: "leo@homelab".into(),
                    subject: "Manual policy tweak".into(),
                }),
                reason: "manual human edit".into(),
            },
        }],
    };
    proc2.push(0, "", ""); // git status --porcelain
    proc2.push(0, "", ""); // git checkout main -- src/policy.rs
    proc2.push(0, "", ""); // git diff --quiet main -- src/policy.rs (reconcile verify)
    let mut rec_in =
        MergeOrchestrateInput::new(ConflictScanInput::new("main", "feature/agy").unwrap()).unwrap();
    rec_in.ci_signal = Some(CiReconciliationSignal::ReconciliationNeeded);
    rec_in.precomputed_context = Some(manual_ctx);
    let rec_rep = svc2.merge_orchestrate(&rec_in).unwrap();
    assert_eq!(rec_rep.status, MergeOrchestrateStatus::Reconciled);
    assert_eq!(rec_rep.exit_code(), 0);
    assert_eq!(rec_rep.executed_steps.len(), 2);
    assert!(matches!(
        rec_rep.executed_steps[0].step,
        MergeStep::PreserveManual { .. }
    ));
    assert!(matches!(
        rec_rep.executed_steps[1].step,
        MergeStep::Reconcile { .. }
    ));

    // 3. Stop-on-divergence: step 0 (Rebase) fails -> aborts rebase, executes 0 further steps, re-expresses context.
    let fs3 = RecordingFs::default();
    let proc3 = ScriptedProc::default();
    let svc3 = build_service(fs3, proc3.clone());
    let mixed_ctx = ConflictContext {
        base: "main".into(),
        candidate: "feature/agy".into(),
        merge_base: sha('0'),
        verdict: ScanVerdict::MechanicallyResolvable,
        conflicts: vec![
            ClassifiedConflict {
                path: "src/owned.rs".into(),
                class: ConflictClass::TaskOwned,
                action: ConflictAction::ReplayTask,
                evidence: ConflictEvidence {
                    owning_task: Some("task-1".into()),
                    generator: None,
                    last_human_edit: None,
                    reason: "owned".into(),
                },
            },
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
        ],
    };
    proc3.push(0, "", ""); // git status --porcelain
    proc3.push(1, "", "conflict during rebase"); // step 0 (Rebase) fails!
    proc3.push(0, "", ""); // git rebase --abort
                           // Re-express context via read-only conflict_scan:
    proc3.push(0, &format!("{}\n", sha('0')), ""); // merge-base
    proc3.push(1, "deadbeef\nsrc/owned.rs\n", ""); // merge-tree
    proc3.push(
        0,
        &format!("{}\x1fforge-bot\x1fbot@forge\x1fdiverged\n", sha('9')),
        "",
    ); // git log

    let mut div_in =
        MergeOrchestrateInput::new(ConflictScanInput::new("main", "feature/agy").unwrap()).unwrap();
    div_in.precomputed_context = Some(mixed_ctx);
    let div_rep = svc3.merge_orchestrate(&div_in).unwrap();
    assert_eq!(div_rep.status, MergeOrchestrateStatus::StoppedDiverged);
    assert_eq!(div_rep.exit_code(), 4);
    assert_eq!(div_rep.plan.steps.len(), 2);
    assert_eq!(
        div_rep.executed_steps.len(),
        1,
        "must stop immediately at first divergence and execute zero further steps"
    );
    assert!(div_rep.reexpressed_context.is_some());
    // Ensure generator command ("forge-repo") was NEVER invoked after rebase diverged.
    assert!(proc3.calls().iter().all(|c| c.program != "forge-repo"));
}

struct TempGitRepo {
    root: PathBuf,
}

impl TempGitRepo {
    fn new(prefix: &str) -> Self {
        let base = Path::new("/tmp")
            .canonicalize()
            .unwrap_or_else(|_| std::env::temp_dir());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = base.join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(&self.root)
            .env("GIT_AUTHOR_NAME", "Leonardo Rocha")
            .env("GIT_AUTHOR_EMAIL", "leo@homelab")
            .env("GIT_COMMITTER_NAME", "Leonardo Rocha")
            .env("GIT_COMMITTER_EMAIL", "leo@homelab")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.root.join(rel);
        if let Some(p) = full.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::write(full, content).unwrap();
    }

    fn snapshot_refs_and_tree(&self) -> (BTreeMap<String, Vec<u8>>, Vec<u8>, Vec<u8>) {
        let mut tree = BTreeMap::new();
        collect_files(&self.root, &self.root, Some(".git"), &mut tree);
        let head = std::fs::read(self.root.join(".git/HEAD")).unwrap();
        let index = std::fs::read(self.root.join(".git/index")).unwrap();
        (tree, head, index)
    }
}

impl Drop for TempGitRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn collect_files(
    base: &Path,
    dir: &Path,
    skip_name: Option<&str>,
    out: &mut BTreeMap<String, Vec<u8>>,
) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if skip_name.is_some_and(|s| entry.file_name() == s) {
            continue;
        }
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            collect_files(base, &path, skip_name, out);
        } else if entry.file_type().unwrap().is_file() {
            let rel = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            out.insert(rel, std::fs::read(&path).unwrap());
        }
    }
}

#[test]
fn real_git_repo_pin_refresh_uses_isolated_worktree_and_leaves_zero_trace_on_refusal() {
    let repo = TempGitRepo::new("forge-gen2-wt");
    repo.git(&["init", "-b", "main"]);
    // Pin isolated repo-local identity so the test never relies on ambient host gitconfig or OS GECOS.
    repo.git(&["config", "user.useConfigOnly", "true"]);
    repo.git(&["config", "user.name", "Leonardo Rocha"]);
    repo.git(&["config", "user.email", "leo@homelab"]);
    repo.write("base.txt", "v1\n");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "base"]);
    let old_base = repo.git(&["rev-parse", "HEAD"]);

    // Candidate branch adds a clean disjoint file.
    repo.git(&["checkout", "-b", "feature/task-1"]);
    repo.write("task.txt", "task change\n");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "task work"]);
    let old_candidate = repo.git(&["rev-parse", "HEAD"]);

    // Main advances with a disjoint change.
    repo.git(&["checkout", "main"]);
    repo.write("main_only.txt", "main advanced\n");
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "advance main"]);
    let new_base = repo.git(&["rev-parse", "HEAD"]);

    let group = register(Config::for_repo_root(&repo.root)).unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().unwrap();

    // 1. Failing gate refusal: candidate ref, checkout, and worktree list remain untouched!
    let before = repo.snapshot_refs_and_tree();
    let fail_in = PinRefreshInput {
        task_base_revision: old_base.clone(),
        main_tip: MainTipSource::Explicit {
            sha: new_base.clone(),
        },
        candidate: "feature/task-1".into(),
        workflow_policy_digest: digest('2'),
        recipe_policy_digest: digest('1'),
        generation_count: 0,
        actor: PinRefreshActor::new("operator", "leonardo"),
        gates: vec![GateSpec::new("failing-gate", "false", Vec::new())],
    };
    let fail_rep = svc.pin_refresh(&fail_in).unwrap();
    assert_eq!(fail_rep.status, PinRefreshStatus::Refused);
    assert_eq!(fail_rep.refusal, Some(PinRefreshRefusal::GateFailed));
    assert_eq!(fail_rep.exit_code(), 2);
    assert_eq!(fail_rep.gate_evidence[0].exit_code, 1);
    assert_eq!(
        repo.git(&["rev-parse", "feature/task-1"]),
        old_candidate,
        "candidate ref must remain untouched on gate refusal"
    );
    assert_eq!(before, repo.snapshot_refs_and_tree());
    assert_eq!(
        repo.git(&["worktree", "list", "--porcelain"])
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count(),
        1,
        "isolated worktree must be discarded on refusal"
    );

    // 2. Passing gate refresh: candidate ref updates once, caller checkout stays on main, 0 leftover worktrees!
    let pass_in = PinRefreshInput {
        gates: vec![GateSpec::new("passing-gate", "true", Vec::new())],
        ..fail_in
    };
    let pass_rep = svc.pin_refresh(&pass_in).unwrap();
    assert_eq!(pass_rep.status, PinRefreshStatus::Refreshed);
    assert_eq!(pass_rep.exit_code(), 0);
    let audit = pass_rep.audit_record.expect("audit emitted");
    assert!(audit.candidate.content_preserved);
    assert_eq!(audit.candidate.expected_tree, audit.candidate.actual_tree);
    assert_eq!(
        repo.git(&["rev-parse", "feature/task-1"]),
        audit.candidate.new_commit,
        "candidate ref must point to the rebased commit"
    );
    assert_eq!(
        before,
        repo.snapshot_refs_and_tree(),
        "caller checkout on main must never be mutated by isolated worktree refresh"
    );
    assert_eq!(
        repo.git(&["worktree", "list", "--porcelain"])
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count(),
        1,
        "isolated worktree must be cleaned up after refresh"
    );
}

#[test]
fn forge_repo_cli_gen2_emits_json_and_exact_addendum_exit_codes() {
    let bin = env!("CARGO_BIN_EXE_forge-repo");

    // 1. pin-refresh with empty gates -> exit 2 + JSON refusal.
    let no_gates = Command::new(bin)
        .args([
            "pin-refresh",
            "--task-base",
            &sha('a'),
            "--main-tip",
            &sha('b'),
            "--candidate",
            "feature/agy",
            "--workflow-digest",
            &digest('2'),
            "--recipe-digest",
            &digest('1'),
            "--actor-id",
            "leonardo",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(no_gates.status.code(), Some(2));
    let j1: Value = serde_json::from_slice(&no_gates.stdout).unwrap();
    assert_eq!(j1["status"], "refused");
    assert_eq!(j1["refusal"], "gates-required");

    // 2. pin-refresh with generation 1 -> exit 2 + JSON refusal.
    let gen_limit = Command::new(bin)
        .args([
            "pin-refresh",
            "--task-base",
            &sha('a'),
            "--main-tip",
            &sha('b'),
            "--candidate",
            "feature/agy",
            "--workflow-digest",
            &digest('2'),
            "--recipe-digest",
            &digest('1'),
            "--generation",
            "1",
            "--actor-id",
            "leonardo",
            "--gate",
            "ok=true",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(gen_limit.status.code(), Some(2));
    let j2: Value = serde_json::from_slice(&gen_limit.stdout).unwrap();
    assert_eq!(j2["status"], "refused");
    assert_eq!(j2["refusal"], "generation-limit-exceeded");

    // 3. merge-orchestrate on clean HEAD vs HEAD -> exit 0 + JSON status clean.
    let repo = TempGitRepo::new("forge-gen2-cli");
    repo.git(&["init", "-b", "main"]);
    repo.git(&["commit", "--allow-empty", "-m", "fixture"]);
    let clean = Command::new(bin)
        // The CLI resolves its repository root from its build location.
        .env("GIT_DIR", repo.root.join(".git"))
        .env("GIT_WORK_TREE", &repo.root)
        .args([
            "merge-orchestrate",
            "--base",
            "HEAD",
            "--candidate",
            "HEAD",
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(
        clean.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&clean.stderr)
    );
    let j3: Value = serde_json::from_slice(&clean.stdout).unwrap();
    assert_eq!(j3["status"], "clean");
}

/// Process adapter delegating to `forge_clients::process::SystemProcessClient` with a
/// cleared git config environment and NO author/committer identity set, so real
/// `git rebase --onto` fails to create commits.
#[derive(Clone, Copy, Debug, Default)]
struct IdentityUnsetSystemProc;

impl IoClient for IdentityUnsetSystemProc {
    type Request = RepoProcRequest;
    type Response = RepoProcResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut set = BTreeMap::from([
            ("GIT_CONFIG_NOSYSTEM".to_string(), "1".to_string()),
            ("GIT_CONFIG_GLOBAL".to_string(), "/dev/null".to_string()),
        ]);
        for (k, v) in request.env_overrides {
            set.insert(k, v);
        }
        let mut argv = vec![request.program];
        argv.extend(request.args);
        let resp = forge_clients::process::SystemProcessClient::allowing_unbounded()
            .execute(forge_clients::process::ProcessRequest {
                argv,
                cwd: request.cwd,
                env: forge_clients::process::EnvPolicy::Cleared {
                    retain: vec!["PATH".to_string()],
                    set,
                },
                stdin: forge_clients::process::StdinPolicy::Null,
                stdio: forge_clients::process::StdioPolicy::Capture {
                    max_stdout: None,
                    max_stderr: None,
                    discard_stderr: false,
                },
                timeout: forge_clients::process::TimeoutPolicy::Bounded(
                    std::time::Duration::from_secs(30),
                ),
                teardown: forge_clients::process::TeardownPolicy::KillChild,
                credentials: None,
            })
            .map_err(|e| RepoToolError::Process(e.to_string()))?;
        Ok(RepoProcResponse {
            exit_code: resp.status.code().unwrap_or(-1),
            stdout: resp.stdout,
            stderr: resp.stderr,
        })
    }
}

#[test]
fn real_git_repo_pin_refresh_refuses_rebase_failed_when_identity_unset() {
    let repo = TempGitRepo::new("forge-gen2-rebase-failed");
    repo.git(&["init", "--initial-branch=main"]);
    repo.write("base.txt", "v1\n");
    repo.git(&["add", "base.txt"]);
    repo.git(&["commit", "-m", "init"]);
    let old_base = repo.git(&["rev-parse", "HEAD"]);

    repo.git(&["checkout", "-b", "feature/task-ident"]);
    repo.write("task.txt", "work\n");
    repo.git(&["add", "task.txt"]);
    repo.git(&["commit", "-m", "task work"]);
    let old_candidate = repo.git(&["rev-parse", "HEAD"]);

    repo.git(&["checkout", "main"]);
    repo.write("main_only.txt", "main\n");
    repo.git(&["add", "main_only.txt"]);
    repo.git(&["commit", "-m", "main advance"]);
    let _new_base = repo.git(&["rev-parse", "HEAD"]);
    // Ensure git does not guess identity from OS GECOS/hostname when user.name/user.email are unset.
    repo.git(&["config", "user.useConfigOnly", "true"]);

    let before_candidate = repo.git(&["rev-parse", "refs/heads/feature/task-ident"]);
    assert_eq!(before_candidate, old_candidate);

    let cfg = Config::for_repo_root(&repo.root);
    let frozen = Registry::new()
        .register(
            register_with(
                cfg,
                forge_repo_tools::SystemRepoFs,
                IdentityUnsetSystemProc,
                MemoryQaDriver::returning(QaDriverOutcome::Passed),
            )
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap();
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().unwrap();

    let input = PinRefreshInput {
        task_base_revision: old_base,
        main_tip: MainTipSource::GitRef {
            reference: "refs/heads/main".into(),
        },
        candidate: "feature/task-ident".into(),
        workflow_policy_digest: digest('2'),
        recipe_policy_digest: digest('1'),
        generation_count: 0,
        actor: PinRefreshActor::new("operator", "leonardo"),
        gates: vec![GateSpec::new("ok", "/usr/bin/true", Vec::new())],
    };

    let report = svc.pin_refresh(&input).unwrap();
    assert_eq!(report.exit_code(), 2);
    assert_eq!(report.status, PinRefreshStatus::Refused);
    assert_eq!(report.refusal, Some(PinRefreshRefusal::RebaseFailed));
    assert!(report.audit_record.is_none());
    let underlying = report
        .underlying_error
        .as_deref()
        .expect("underlying_error populated on RebaseFailed");
    assert!(!underlying.is_empty());

    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["refusal"], "rebase-failed");
    assert!(json.get("audit_record").is_none());
    assert!(json["underlying_error"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));

    // Candidate ref and worktrees remain untouched after RebaseFailed.
    assert_eq!(
        repo.git(&["rev-parse", "refs/heads/feature/task-ident"]),
        before_candidate
    );
    let worktrees = repo.git(&["worktree", "list", "--porcelain"]);
    assert_eq!(
        worktrees
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count(),
        1
    );
}

#[test]
fn forge_repo_cli_supports_help_root_flags_and_rejects_vacuous_scans() {
    let bin = env!("CARGO_BIN_EXE_forge-repo");
    let rust_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .to_path_buf();

    // 1. Top-level and per-subcommand -h/--help exit 0 and print usage.
    for args in [
        &["--help"][..],
        &["-h"][..],
        &["check-process-exec", "--help"][..],
        &["check-imports", "-h"][..],
        &["check-core-layers", "--help"][..],
        &["check-deps", "--help"][..],
        &["rust-ast", "--help"][..],
        &["pin-refresh", "--help"][..],
    ] {
        let out = Command::new(bin).args(args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "help failed for {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("usage: forge-repo"),
            "missing usage for {args:?}: {stdout}"
        );
    }

    // 2. Unknown --* flags and both --root + positional fail loudly (exit 2), never silently treated as paths.
    for bad_args in [
        &["check-process-exec", "--bogus"][..],
        &["check-imports", "--unknown-flag"][..],
        &["check-core-layers", "--root"][..],
        &["check-deps", "--root", "src/rust", "extra"][..],
        &["rust-ast", "--root", "--other"][..],
    ] {
        let out = Command::new(bin).args(bad_args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for {bad_args:?}, got {:?}",
            out.status.code()
        );
    }

    // 3. Both `--root <PATH>` and positional `<PATH>` work on check-process-exec & check-core-layers.
    for args in [
        &["check-process-exec", "--root", rust_root.to_str().unwrap()][..],
        &["check-process-exec", rust_root.to_str().unwrap()][..],
        &["check-core-layers", "--root", rust_root.to_str().unwrap()][..],
        &["check-core-layers", rust_root.to_str().unwrap()][..],
    ] {
        let out = Command::new(bin).args(args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "failed for {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 4. Pointing any check-* subcommand at an empty temp dir fails non-zero (no vacuous pass).
    let base = Path::new("/tmp")
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir());
    let empty_dir = base.join(format!("forge-repo-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&empty_dir);
    std::fs::create_dir_all(&empty_dir).unwrap();

    for subcmd in [
        "check-process-exec",
        "check-imports",
        "check-core-layers",
        "check-deps",
    ] {
        let out = Command::new(bin)
            .args([subcmd, "--root", empty_dir.to_str().unwrap()])
            .output()
            .unwrap();
        assert_ne!(
            out.status.code(),
            Some(0),
            "{subcmd} unexpectedly exited 0 on empty dir"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("vacuous scan"),
            "{subcmd} missing vacuous scan error in stderr: {stderr}"
        );
    }

    let _ = std::fs::remove_dir_all(&empty_dir);
}
