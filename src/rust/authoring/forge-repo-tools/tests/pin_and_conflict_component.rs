//! Component tests for `forge-repo pin-check` and `forge-repo conflict-scan`:
//! 1. Proves `PinContext` / `ConflictScanInput` validation fails BEFORE any
//!    git or filesystem port call (0 calls to injected `IoClient` doubles).
//! 2. Exercises both commands through `boot::register_with` -> `Registry::freeze`
//!    -> `RepoToolsService` over scripted git/FS doubles.
//! 3. Proves byte-identical zero mutation (working tree, refs, HEAD, and index)
//!    against a real disposable Git repository on BOTH success and error paths.
//! 4. Exercises the compiled `forge-repo` CLI binary with `--format json`.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_repo_tools::boot::{register, register_with, Config};
use forge_repo_tools::{
    ConflictAction, ConflictClass, ConflictScanInput, GeneratorRule, MainTipSource, PinCheckInput,
    PinVerdict, QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
    RepoProcResponse, RepoToolError, ScanVerdict,
};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
struct CountingFs {
    calls: Arc<Mutex<Vec<RepoFsRequest>>>,
}

impl CountingFs {
    fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl IoClient for CountingFs {
    type Request = RepoFsRequest;
    type Response = RepoFsResponse;
    type Error = RepoToolError;

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.lock().unwrap().push(request);
        Ok(RepoFsResponse::Unit)
    }
}

#[derive(Clone, Default)]
struct ScriptedProc {
    responses: Arc<Mutex<VecDeque<Result<RepoProcResponse, RepoToolError>>>>,
    calls: Arc<Mutex<Vec<RepoProcRequest>>>,
}

impl ScriptedProc {
    fn push_ok(&self, exit_code: i32, stdout: &str, stderr: &str) {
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

#[test]
fn invalid_contexts_fail_before_any_git_or_fs_io() {
    let fs = CountingFs::default();
    let proc = ScriptedProc::default();
    let group = register_with(
        Config::for_repo_root("/virtual/repo"),
        fs.clone(),
        proc.clone(),
        StubQa,
    )
    .expect("register_with is effect-free");
    let frozen = Registry::new()
        .register(group)
        .unwrap()
        .freeze()
        .expect("registry freeze succeeds");
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().expect("service created");

    // 1. Invalid PinCheckInput fails before any git/FS call.
    let bad_pin = PinCheckInput {
        task_base_revision: "not-a-sha".into(),
        main_tip: MainTipSource::GitRef {
            reference: "origin/main".into(),
        },
        workflow_policy_digest: digest('1'),
        recipe_policy_digest: digest('1'),
        generation_count: 0,
    };
    assert!(matches!(
        svc.pin_check(&bad_pin),
        Err(RepoToolError::Config(_))
    ));
    assert_eq!(
        proc.call_count(),
        0,
        "invalid PinContext must perform 0 proc calls"
    );
    assert_eq!(
        fs.call_count(),
        0,
        "invalid PinContext must perform 0 fs calls"
    );

    // 2. Invalid ConflictScanInput fails before any git/FS call.
    let bad_scan = ConflictScanInput {
        base: "--upload-pack=evil".into(),
        candidate: "feature/agy".into(),
        task_id: None,
        task_owned_paths: Vec::new(),
        generated_rules: Vec::new(),
        human_authors: Vec::new(),
    };
    assert!(matches!(
        svc.conflict_scan(&bad_scan),
        Err(RepoToolError::Config(_))
    ));
    assert_eq!(
        proc.call_count(),
        0,
        "invalid ConflictScanInput must perform 0 proc calls"
    );
    assert_eq!(
        fs.call_count(),
        0,
        "invalid ConflictScanInput must perform 0 fs calls"
    );
}

#[test]
fn pin_check_and_conflict_scan_run_over_boot_registered_doubles() {
    let fs = CountingFs::default();
    let proc = ScriptedProc::default();
    let group = register_with(
        Config::for_repo_root("/virtual/repo"),
        fs.clone(),
        proc.clone(),
        StubQa,
    )
    .unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().unwrap();

    // pin-check with --main-ref resolves main tip read-only via git rev-parse.
    proc.push_ok(0, &format!("{}\n", sha('b')), "");
    let pin_in =
        PinCheckInput::with_main_ref(sha('a'), "origin/main", digest('2'), digest('1'), 1).unwrap();
    let report = svc.pin_check(&pin_in).unwrap();
    assert_eq!(report.verdict, PinVerdict::Both);
    assert_eq!(report.base_revision.as_ref().unwrap().old, sha('a'));
    assert_eq!(report.base_revision.as_ref().unwrap().new, sha('b'));
    assert_eq!(report.policy_digest.as_ref().unwrap().old, digest('1'));
    assert_eq!(report.policy_digest.as_ref().unwrap().new, digest('2'));
    assert_eq!(proc.call_count(), 1);
    assert_eq!(fs.call_count(), 0);
    assert_eq!(proc.calls()[0].args[0], "rev-parse");

    // conflict-scan over doubles classifies generated + manual-change + task-owned.
    let mb = sha('0');
    proc.push_ok(0, &format!("{mb}\n"), ""); // merge-base
    proc.push_ok(
        1,
        "deadbeef\nsrc/rust/target/ui-assets/app.js\nsrc/rust/runtime/forge-work/src/policy.rs\nsrc/rust/runtime/forge-work/src/owned.rs\n",
        "",
    ); // merge-tree
       // merge-tree paths sort runtime/ before target/. Script the histories in that order.
       // owned.rs
    proc.push_ok(
        0,
        &format!("{}\x1fcodex-worker\x1fcodex@forge\x1fFormat\n", sha('2')),
        "",
    );
    // policy.rs
    proc.push_ok(
        0,
        &format!(
            "{}\x1fLeonardo Rocha\x1fleo@homelab\x1fManual hotfix\n",
            sha('3')
        ),
        "",
    );

    // ui-assets/app.js
    proc.push_ok(
        0,
        &format!("{}\x1fforge-bot\x1fbot@forge\x1fRebuild UI\n", sha('1')),
        "",
    );

    let mut scan_in = ConflictScanInput::new("main", "feature/task-7").unwrap();
    scan_in.task_id = Some("task-7".into());
    scan_in.task_owned_paths = vec!["src/rust/runtime/forge-work/src/owned.rs".into()];
    let ctx = svc.conflict_scan(&scan_in).unwrap();
    assert_eq!(ctx.verdict, ScanVerdict::MechanicallyResolvable);
    assert_eq!(ctx.conflicts.len(), 3);
    let by_path = |path: &str| {
        ctx.conflicts
            .iter()
            .find(|entry| entry.path == path)
            .expect("fixture path")
    };
    let generated = by_path("src/rust/target/ui-assets/app.js");
    let owned = by_path("src/rust/runtime/forge-work/src/owned.rs");
    let manual = by_path("src/rust/runtime/forge-work/src/policy.rs");
    assert_eq!(generated.class, ConflictClass::Generated);
    assert_eq!(generated.action, ConflictAction::RegenerateNeverHandMerge);
    assert_eq!(owned.class, ConflictClass::TaskOwned);
    assert_eq!(owned.action, ConflictAction::ReplayTask);
    assert_eq!(manual.class, ConflictClass::ManualChange);
    assert_eq!(manual.action, ConflictAction::Preserve);
    assert_eq!(
        manual
            .evidence
            .last_human_edit
            .as_ref()
            .map(|e| e.author.as_str()),
        Some("Leonardo Rocha")
    );
    assert_eq!(fs.call_count(), 0);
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
        std::fs::create_dir_all(&root).expect("create temp git repo dir");
        Self { root }
    }

    fn git(&self, args: &[&str], author_name: &str, author_email: &str) -> String {
        let out = Command::new("git")
            .current_dir(&self.root)
            .env("GIT_AUTHOR_NAME", author_name)
            .env("GIT_AUTHOR_EMAIL", author_email)
            .env("GIT_COMMITTER_NAME", author_name)
            .env("GIT_COMMITTER_EMAIL", author_email)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .output()
            .expect("spawn git");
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
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(full, content).unwrap();
    }

    /// Snapshot every working-tree file, `.git/HEAD`, all `.git/refs/**`,
    /// `.git/packed-refs` (if present), and `.git/index` as exact bytes.
    fn snapshot_tree_refs_index(&self) -> RepoByteSnapshot {
        let mut worktree = BTreeMap::new();
        collect_files(&self.root, &self.root, Some(".git"), &mut worktree);

        let mut refs = BTreeMap::new();
        let git_dir = self.root.join(".git");
        let head = std::fs::read(git_dir.join("HEAD")).expect("read .git/HEAD");
        let refs_dir = git_dir.join("refs");
        if refs_dir.is_dir() {
            collect_files(&refs_dir, &refs_dir, None, &mut refs);
        }
        let packed_refs = std::fs::read(git_dir.join("packed-refs")).ok();
        let index = std::fs::read(git_dir.join("index")).expect("read .git/index");

        RepoByteSnapshot {
            worktree,
            head,
            refs,
            packed_refs,
            index,
        }
    }
}

impl Drop for TempGitRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[derive(Debug, PartialEq, Eq)]
struct RepoByteSnapshot {
    worktree: BTreeMap<String, Vec<u8>>,
    head: Vec<u8>,
    refs: BTreeMap<String, Vec<u8>>,
    packed_refs: Option<Vec<u8>>,
    index: Vec<u8>,
}

fn collect_files(
    base: &Path,
    dir: &Path,
    skip_name: Option<&str>,
    out: &mut BTreeMap<String, Vec<u8>>,
) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        if skip_name.is_some_and(|s| name == s) {
            continue;
        }
        let path = entry.path();
        let ft = entry.file_type().unwrap();
        if ft.is_dir() {
            collect_files(base, &path, skip_name, out);
        } else if ft.is_file() {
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
fn real_git_repo_zero_mutation_on_success_and_error_paths() {
    let repo = TempGitRepo::new("forge-gen1-zero-mut");
    repo.git(&["init", "-b", "main"], "Leonardo Rocha", "leo@homelab");
    repo.write("policy.rs", "pub const TIMEOUT: u64 = 10;\n");
    repo.write("src/rust/target/ui-assets/app.js", "// v1\n");
    repo.write("shared.rs", "pub fn route() -> u8 { 1 }\n");
    repo.git(&["add", "."], "Leonardo Rocha", "leo@homelab");
    repo.git(
        &["commit", "-m", "initial base"],
        "Leonardo Rocha",
        "leo@homelab",
    );
    let base_sha = repo.git(&["rev-parse", "HEAD"], "Leonardo Rocha", "leo@homelab");

    // Diverging candidate branch.
    repo.git(
        &["checkout", "-b", "feature/candidate"],
        "codex-worker",
        "codex@forge",
    );
    repo.write("policy.rs", "pub const TIMEOUT: u64 = 20;\n");
    repo.write("src/rust/target/ui-assets/app.js", "// candidate build\n");
    repo.write("shared.rs", "pub fn route() -> u8 { 2 }\n");
    repo.git(&["add", "."], "codex-worker", "codex@forge");
    repo.git(
        &["commit", "-m", "candidate changes"],
        "codex-worker",
        "codex@forge",
    );

    // Advance main with a manual human edit + generated change + bot change.
    repo.git(&["checkout", "main"], "Leonardo Rocha", "leo@homelab");
    repo.write("policy.rs", "pub const TIMEOUT: u64 = 30;\n");
    repo.git(&["add", "policy.rs"], "Leonardo Rocha", "leo@homelab");
    repo.git(
        &["commit", "-m", "human timeout fix"],
        "Leonardo Rocha",
        "leo@homelab",
    );

    repo.write("src/rust/target/ui-assets/app.js", "// main build\n");
    repo.write("shared.rs", "pub fn route() -> u8 { 3 }\n");
    repo.git(&["add", "."], "forge-bot", "bot@forge");
    repo.git(&["commit", "-m", "bot update"], "forge-bot", "bot@forge");
    let main_tip = repo.git(&["rev-parse", "HEAD"], "forge-bot", "bot@forge");

    // Also leave a dirty working-tree file AND a staged index edit to prove neither changes.
    repo.write("staged.txt", "staged content\n");
    repo.git(&["add", "staged.txt"], "Leonardo Rocha", "leo@homelab");
    repo.write("untracked_dirty.txt", "keep me untouched\n");

    let before = repo.snapshot_tree_refs_index();

    let group = register(Config::for_repo_root(&repo.root)).expect("register effect-free");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    let svc = factories.service.create().expect("service created");

    // 1. pin-check success (stale-base against real main ref).
    let pin_in =
        PinCheckInput::with_main_ref(&base_sha, "main", digest('1'), digest('1'), 0).unwrap();
    let pin_report = svc.pin_check(&pin_in).expect("pin_check succeeds");
    assert_eq!(pin_report.verdict, PinVerdict::StaleBase);
    assert_eq!(pin_report.base_revision.as_ref().unwrap().old, base_sha);
    assert_eq!(pin_report.base_revision.as_ref().unwrap().new, main_tip);
    assert_eq!(
        before,
        repo.snapshot_tree_refs_index(),
        "pin-check (success) mutated tree/refs/index"
    );

    // 2. pin-check error path (missing ref).
    let bad_ref_pin = PinCheckInput::with_main_ref(
        &base_sha,
        "refs/heads/does-not-exist",
        digest('1'),
        digest('1'),
        0,
    )
    .unwrap();
    assert!(svc.pin_check(&bad_ref_pin).is_err());
    assert_eq!(
        before,
        repo.snapshot_tree_refs_index(),
        "pin-check (error) mutated tree/refs/index"
    );

    // 3. conflict-scan success (real 3-way conflict across generated, manual-change, shared-semantic).
    let mut scan_in = ConflictScanInput::new("main", "feature/candidate").unwrap();
    scan_in.generated_rules = vec![GeneratorRule::new(
        "src/rust/target/ui-assets/",
        "forge-repo ui build",
    )];
    let scan_ctx = svc.conflict_scan(&scan_in).expect("conflict_scan succeeds");
    assert_eq!(scan_ctx.verdict, ScanVerdict::NeedsJudgment);
    assert_eq!(scan_ctx.conflicts.len(), 3);
    let by_path: BTreeMap<&str, _> = scan_ctx
        .conflicts
        .iter()
        .map(|c| (c.path.as_str(), c))
        .collect();
    assert_eq!(by_path["policy.rs"].class, ConflictClass::ManualChange);
    assert_eq!(by_path["policy.rs"].action, ConflictAction::Preserve);
    assert_eq!(
        by_path["src/rust/target/ui-assets/app.js"].class,
        ConflictClass::Generated
    );
    assert_eq!(
        by_path["src/rust/target/ui-assets/app.js"].action,
        ConflictAction::RegenerateNeverHandMerge
    );
    assert_eq!(by_path["shared.rs"].class, ConflictClass::SharedSemantic);
    assert_eq!(
        by_path["shared.rs"].action,
        ConflictAction::EscalateAsDecision
    );
    assert_eq!(
        before,
        repo.snapshot_tree_refs_index(),
        "conflict-scan (conflicting) mutated tree/refs/index"
    );

    // 4. conflict-scan clean (main vs main).
    let clean_in = ConflictScanInput::new("main", "main").unwrap();
    let clean_ctx = svc.conflict_scan(&clean_in).expect("clean scan succeeds");
    assert_eq!(clean_ctx.verdict, ScanVerdict::Clean);
    assert!(clean_ctx.conflicts.is_empty());
    assert_eq!(
        before,
        repo.snapshot_tree_refs_index(),
        "conflict-scan (clean) mutated tree/refs/index"
    );

    // 5. conflict-scan error path (nonexistent candidate ref).
    let bad_scan = ConflictScanInput::new("main", "refs/heads/no-such-candidate").unwrap();
    assert!(svc.conflict_scan(&bad_scan).is_err());
    assert_eq!(
        before,
        repo.snapshot_tree_refs_index(),
        "conflict-scan (error) mutated tree/refs/index"
    );
}

#[test]
fn forge_repo_cli_emits_json_for_pin_check_and_conflict_scan() {
    let bin = env!("CARGO_BIN_EXE_forge-repo");

    // 1. pin-check --format json (all fields explicit).
    let out = Command::new(bin)
        .args([
            "pin-check",
            "--task-base",
            &sha('a'),
            "--main-tip",
            &sha('b'),
            "--workflow-digest",
            &digest('2'),
            "--recipe-digest",
            &digest('1'),
            "--generation",
            "1",
            "--format",
            "json",
        ])
        .output()
        .expect("run forge-repo pin-check");
    assert!(
        out.status.success(),
        "pin-check exited non-zero: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("valid JSON output");
    assert_eq!(parsed["verdict"], "both");
    assert_eq!(parsed["base_revision"]["old"], sha('a'));
    assert_eq!(parsed["base_revision"]["new"], sha('b'));
    assert_eq!(parsed["policy_digest"]["old"], digest('1'));
    assert_eq!(parsed["policy_digest"]["new"], digest('2'));

    // 2. pin-check rejects invalid SHA with non-zero exit.
    let bad = Command::new(bin)
        .args([
            "pin-check",
            "--task-base",
            "bad-sha",
            "--main-tip",
            &sha('b'),
            "--workflow-digest",
            &digest('2'),
            "--recipe-digest",
            &digest('1'),
            "--format",
            "json",
        ])
        .output()
        .expect("run invalid pin-check");
    assert!(!bad.status.success(), "invalid pin-check must fail");

    // 3. conflict-scan --format json against HEAD vs HEAD (clean, zero mutation).
    let repo = TempGitRepo::new("forge-cli-conflict");
    repo.git(&["init", "-b", "main"], "Forge Test", "forge@example.test");
    repo.write("fixture.txt", "conflict scan fixture\n");
    repo.git(&["add", "fixture.txt"], "Forge Test", "forge@example.test");
    repo.git(
        &["commit", "-m", "add conflict scan fixture"],
        "Forge Test",
        "forge@example.test",
    );
    let scan = Command::new(bin)
        .env("GIT_DIR", repo.root.join(".git"))
        .env("GIT_WORK_TREE", &repo.root)
        .args([
            "conflict-scan",
            "--base",
            "HEAD",
            "--candidate",
            "HEAD",
            "--format",
            "json",
        ])
        .output()
        .expect("run forge-repo conflict-scan");
    assert!(
        scan.status.success(),
        "conflict-scan exited non-zero: {}",
        String::from_utf8_lossy(&scan.stderr)
    );
    let scan_json: Value = serde_json::from_slice(&scan.stdout).expect("valid JSON output");
    assert_eq!(scan_json["verdict"], "clean");
    assert_eq!(scan_json["conflicts"], serde_json::json!([]));
}
