use super::{AntigravitySessionProvider, CodexSessionProvider, MAX_RECORDED_AT, MAX_RECORD_BYTES};
use crate::worker::config::parse_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::{GitRunner, SessionPort};
use crate::worker::types::SessionSelection;
use crate::worker::workspace::WorkspaceLease;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc,
};

const TASK: &str = "a0000000-0000-4000-8000-000000000001";
const FIRST: &str = "a0000000-0000-4000-8000-000000000002";
const SECOND: &str = "a0000000-0000-4000-8000-000000000003";
const THREAD: &str = "a0000000-0000-4000-8000-000000000004";
const OTHER_THREAD: &str = "a0000000-0000-4000-8000-000000000005";
const BINARY_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const INITIAL_TIME: i64 = 1_700_000_000;
const TTL: i64 = 120;

struct Fixture {
    root: PathBuf,
    config: crate::worker::config::WorkerConfig,
    lease: Lease,
    workspace: WorkspaceLease,
}

impl Fixture {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("forge-session-test-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        let repository = root.join("repository");
        fs::create_dir(&repository).unwrap();
        let path = root.join("workspace");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("source.txt"), "the stopped implementation").unwrap();
        let config = parse_config(&json!({
            "worker_id": "session-fixture",
            "owner": "forge",
            "database": {
                "host": root.join("socket"), "port": 5432,
                "name": "forge_agent", "user": "forge_coding_worker",
            },
            "account": {"user": "forgeqa", "uid": 1001, "gid": 1001, "home": root.join("home")},
            "workspace_root": root.join("workspaces"),
            "state_root": root.join("state"),
            "projects": {"homelab": repository},
            "profiles": {
                "codex-author": {"backend": "codex", "model": "test-model", "modes": ["plan", "implement", "review"]}
            },
            "binaries": {"codex": root.join("codex")},
            "allow_implement": true,
            "codex_session_ttl_seconds": TTL,
        })).unwrap();
        let base = "b".repeat(40);
        let workspace = WorkspaceLease {
            git_directory: path.join(".git"),
            repository,
            path,
            task_id: TASK.to_string(),
            base_revision: base.clone(),
            source_repository: None,
            execution_branch: None,
        };
        let lease = Lease {
            task_id: TASK.to_string(),
            project_alias: "homelab".into(),
            base_revision: base,
            mode: "implement".into(),
            agent_profile: "codex-author".into(),
            prompt: "private prompt".into(),
            acceptance_criteria: "private acceptance criteria".into(),
            recipe: json!({
                "version": 2, "backend": "codex", "model": "test-model",
                "resource_profile": config.resource_profile, "mode": "implement",
                "generation_token_limit": null, "policy_digest": config.policy_digest(),
            }),
            attempt_id: FIRST.into(),
            attempt_token: "private attempt token".into(),
            worker_id: config.worker_id.clone(),
            incarnation: "fixture-instance".into(),
            lease_expires_at: "2026-12-03T00:10:00Z".into(),
            deadline_at: "2026-12-03T00:40:00Z".into(),
            unit_name: "fixture.scope".into(),
            task_kind: "feature".into(),
            defect: None,
            resume_workspace_digest: None,
            resume_attempt_id: None,
            plan_decision_id: None,
            feedback_id: None,
            feedback_sha256: None,
            repair_source_review_id: None,
            repair_candidate_commit: None,
            scope_plan_decision_id: None,
            parent_task_id: None,
            workflow_id: None,
            workflow_review_id: None,
            review_target_sha256: None,
            workflow_feedback_review_id: None,
            workflow_feedback_sha256: None,
        };
        Self {
            root,
            config,
            lease,
            workspace,
        }
    }

    fn antigravity(&self) -> AntigravitySessionProvider {
        AntigravitySessionProvider::new(self.config.clone())
    }

    fn codex(&self) -> (CodexSessionProvider, Arc<AtomicI64>) {
        let mut provider = CodexSessionProvider::new(self.config.clone());
        let now = Arc::new(AtomicI64::new(INITIAL_TIME));
        let captured = now.clone();
        provider.clock = Box::new(move || captured.load(Ordering::SeqCst));
        (provider, now)
    }

    fn record_path(&self, folder: &str) -> PathBuf {
        self.config
            .state_root
            .join(folder)
            .join(format!("{TASK}.json"))
    }

    fn fresh(&self, provider: &mut dyn SessionPort, git: &mut dyn GitRunner) -> SessionSelection {
        let selected = provider
            .select(&self.lease, &self.workspace, BINARY_DIGEST, git)
            .unwrap();
        assert_eq!(selected.task_id, TASK);
        assert_eq!(selected.attempt_id, FIRST);
        assert_eq!(selected.conversation_id, None);
        assert_eq!(selected.identity.len(), 64);
        selected
    }

    fn resume_lease(&self, git: &mut dyn GitRunner) -> Lease {
        let mut lease = self.lease.clone();
        lease.attempt_id = SECOND.into();
        lease.resume_attempt_id = Some(FIRST.into());
        lease.resume_workspace_digest = Some(self.workspace.digest(git).unwrap());
        lease
    }

    fn remember(
        &self,
        provider: &mut dyn SessionPort,
        git: &mut dyn GitRunner,
    ) -> SessionSelection {
        provider.prepare().unwrap();
        let selection = self.fresh(provider, git);
        provider
            .remember(&selection, &self.workspace, THREAD, git)
            .unwrap();
        selection
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(Default)]
struct StrictGit {
    steps: VecDeque<(Vec<String>, Result<String, WorkerError>)>,
    expected_directory: Option<PathBuf>,
}

impl StrictGit {
    fn bound(
        workspace: &WorkspaceLease,
        steps: impl IntoIterator<Item = (Vec<String>, Result<String, WorkerError>)>,
    ) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            expected_directory: Some(workspace.path.clone()),
        }
    }

    fn assert_complete(&self) {
        assert!(self.steps.is_empty(), "unused Git fixture steps");
    }
}

impl GitRunner for StrictGit {
    fn git(&mut self, path: &Path, args: &[&str]) -> Result<String, WorkerError> {
        let (expected_args, response) = self
            .steps
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected Git request {args:?}"));
        assert_eq!(Some(path), self.expected_directory.as_deref());
        assert_eq!(args, expected_args);
        response
    }
}

fn record(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn mode(path: impl AsRef<Path>) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn assert_session_error<T: std::fmt::Debug>(result: Result<T, WorkerError>) {
    let error = result.unwrap_err();
    assert!(matches!(error, WorkerError::Session(_)), "{error}");
}

#[test]
fn antigravity_reopens_only_the_stopped_previous_attempt_on_the_same_workspace() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let selection = f.remember(&mut f.antigravity(), &mut git);
    let path = f.record_path("sessions");
    let mut resumed_provider = f.antigravity();
    let resume = f.resume_lease(&mut git);
    let workspace_digest = resume.resume_workspace_digest.as_deref().unwrap();

    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    assert_eq!(
        record(&path),
        json!({
            "version": 1, "identity": selection.identity, "attempt_id": FIRST,
            "conversation_id": THREAD, "workspace_digest": workspace_digest,
        })
    );
    let resumed = resumed_provider
        .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
        .unwrap();
    assert_eq!(resumed.attempt_id, SECOND);
    assert_eq!(resumed.identity, selection.identity);
    assert_eq!(resumed.conversation_id.as_deref(), Some(THREAD));

    resumed_provider
        .remember(&resumed, &f.workspace, THREAD, &mut git)
        .unwrap();
    assert_eq!(record(&path)["attempt_id"], SECOND);
    assert_eq!(
        resumed_provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id,
        None,
    );
    resumed_provider.invalidate(&resumed).unwrap();
    resumed_provider.invalidate(&resumed).unwrap();
    assert!(!path.exists());
    assert_eq!(
        resumed_provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id,
        None,
    );
}

#[test]
fn antigravity_keeps_the_saved_hint_but_starts_fresh_after_identity_or_workspace_changes() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let mut provider = f.antigravity();
    let selection = f.remember(&mut provider, &mut git);
    let resume = f.resume_lease(&mut git);
    let path = f.record_path("sessions");
    let previous = fs::read(&path).unwrap();

    let mut other_plan = resume.clone();
    other_plan.scope_plan_decision_id = Some(OTHER_THREAD.into());
    let other = provider
        .select(&other_plan, &f.workspace, BINARY_DIGEST, &mut git)
        .unwrap();
    assert_ne!(other.identity, selection.identity);
    assert_eq!(other.conversation_id, None);
    let other_binary = "c".repeat(64);
    let other = provider
        .select(&resume, &f.workspace, &other_binary, &mut git)
        .unwrap();
    assert_ne!(other.identity, selection.identity);
    assert_eq!(other.conversation_id, None);
    let mut different_receipt = resume.clone();
    different_receipt.resume_workspace_digest = Some("d".repeat(64));
    assert_eq!(
        provider
            .select(&different_receipt, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id,
        None,
    );
    let mut different_attempt = resume.clone();
    different_attempt.resume_attempt_id = Some(OTHER_THREAD.into());
    assert_eq!(
        provider
            .select(&different_attempt, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id,
        None,
    );
    let mut same_attempt = resume.clone();
    same_attempt.attempt_id = FIRST.into();
    assert_eq!(
        provider
            .select(&same_attempt, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id,
        None,
    );
    fs::write(f.workspace.path.join("source.txt"), "changed candidate").unwrap();
    let changed = provider
        .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
        .unwrap();
    assert_eq!(changed.identity, selection.identity);
    assert_eq!(changed.conversation_id, None);
    assert_eq!(fs::read(path).unwrap(), previous);
}

#[test]
fn session_ports_reject_invalid_task_attempt_workspace_and_binary_bindings() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let (mut codex, _) = f.codex();
    let mut antigravity = f.antigravity();
    let mut lease = f.lease.clone();
    let mut foreign_workspace = f.workspace.clone();
    foreign_workspace.task_id = OTHER_THREAD.into();
    let mut foreign_base = f.workspace.clone();
    foreign_base.base_revision = "c".repeat(40);
    for provider in [&mut antigravity as &mut dyn SessionPort, &mut codex] {
        assert_session_error(provider.select(&lease, &foreign_workspace, BINARY_DIGEST, &mut git));
        assert_session_error(provider.select(&lease, &foreign_base, BINARY_DIGEST, &mut git));
        assert_session_error(provider.select(
            &lease,
            &f.workspace,
            &BINARY_DIGEST.to_uppercase(),
            &mut git,
        ));
        lease.task_id = TASK.to_uppercase();
        assert_session_error(provider.select(&lease, &f.workspace, BINARY_DIGEST, &mut git));
        lease.task_id = TASK.into();
        lease.attempt_id = "malformed-attempt".into();
        assert_session_error(provider.select(&lease, &f.workspace, BINARY_DIGEST, &mut git));
        lease.attempt_id = FIRST.into();
        let mut resume = f.resume_lease(&mut git);
        resume.resume_attempt_id = Some("malformed-attempt".into());
        assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));
    }
    assert!(!f.config.state_root.exists());
}

#[test]
fn codex_reopens_the_previous_attempt_through_the_exact_ttl_cutoff() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let (mut provider, now) = f.codex();
    let selection = f.remember(&mut provider, &mut git);
    let path = f.record_path("codex-sessions");
    let resume = f.resume_lease(&mut git);
    assert_eq!(provider.ttl_seconds(), Some(TTL));
    assert_eq!(
        record(&path),
        json!({
            "version": 1, "identity": selection.identity, "attempt_id": FIRST,
            "conversation_id": THREAD, "workspace_digest": resume.resume_workspace_digest,
            "recorded_at": INITIAL_TIME,
        })
    );
    for (time, expected) in [
        (INITIAL_TIME - 1, None),
        (INITIAL_TIME, Some(THREAD)),
        (INITIAL_TIME + TTL, Some(THREAD)),
        (INITIAL_TIME + TTL + 1, None),
    ] {
        now.store(time, Ordering::SeqCst);
        let selected = provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap();
        assert_eq!(
            selected.conversation_id.as_deref(),
            expected,
            "clock {time}"
        );
        assert_eq!(selected.attempt_id, SECOND);
    }

    now.store(MAX_RECORDED_AT + 1, Ordering::SeqCst);
    assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));
    assert_session_error(provider.remember(&selection, &f.workspace, THREAD, &mut git));
    assert_eq!(record(&path)["recorded_at"], INITIAL_TIME);
    provider.invalidate(&selection).unwrap();
    provider.invalidate(&selection).unwrap();
    assert!(!path.exists());
}

#[test]
fn reviews_missing_receipts_and_disabled_ttl_start_without_reading_a_hint() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let (mut codex, _) = f.codex();
    let mut antigravity = f.antigravity();
    for (provider, folder) in [
        (&mut codex as &mut dyn SessionPort, "codex-sessions"),
        (&mut antigravity as &mut dyn SessionPort, "sessions"),
    ] {
        provider.prepare().unwrap();
        let path = f.record_path(folder);
        fs::write(&path, "corrupt record").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let resume = f.resume_lease(&mut git);
        let mut review = resume.clone();
        review.workflow_review_id = Some(OTHER_THREAD.into());
        let mut absent_receipt_digest = resume.clone();
        absent_receipt_digest.resume_workspace_digest = None;
        let mut absent_receipt_attempt = resume.clone();
        absent_receipt_attempt.resume_attempt_id = None;
        for request in [review, absent_receipt_digest, absent_receipt_attempt] {
            let selected = provider
                .select(&request, &f.workspace, BINARY_DIGEST, &mut git)
                .unwrap();
            assert_eq!(selected.conversation_id, None);
        }
        assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));
    }

    let mut plain_review = f.resume_lease(&mut git);
    plain_review.mode = "review".into();
    assert_eq!(
        codex
            .select(&plain_review, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id,
        None,
    );
    codex.ttl_seconds = 0;
    assert_eq!(
        codex
            .select(
                &f.resume_lease(&mut git),
                &f.workspace,
                BINARY_DIGEST,
                &mut git
            )
            .unwrap()
            .conversation_id,
        None,
    );
}

#[test]
fn codex_refuses_malformed_oversized_or_misbound_hint_records() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let (mut provider, _) = f.codex();
    f.remember(&mut provider, &mut git);
    let resume = f.resume_lease(&mut git);
    let path = f.record_path("codex-sessions");
    let valid = record(&path);
    let mut invalid = vec![
        b"[]".to_vec(),
        b"{\"version\":1,\"version\":1}".to_vec(),
        vec![b'x'; MAX_RECORD_BYTES + 1],
    ];
    for (field, value) in [
        ("version", json!(2)),
        ("identity", json!("bad identity")),
        ("workspace_digest", json!("bad digest")),
        ("recorded_at", json!(-1)),
        ("recorded_at", json!(MAX_RECORDED_AT + 1)),
        ("attempt_id", json!(FIRST.to_uppercase())),
        ("conversation_id", json!("bad uuid")),
        ("unexpected_field", json!(true)),
    ] {
        let mut broken = valid.clone();
        broken[field] = value;
        invalid.push(serde_json::to_vec(&broken).unwrap());
    }
    let mut absent = valid.clone();
    absent.as_object_mut().unwrap().remove("recorded_at");
    invalid.push(serde_json::to_vec(&absent).unwrap());
    for raw in invalid {
        fs::write(&path, &raw).unwrap();
        assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));
        assert_eq!(fs::read(&path).unwrap(), raw);
    }

    let mut mismatched = valid.clone();
    mismatched["identity"] = json!("c".repeat(64));
    fs::write(&path, serde_json::to_vec(&mismatched).unwrap()).unwrap();
    assert_eq!(
        provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id,
        None,
    );
    fs::write(&path, serde_json::to_vec(&valid).unwrap()).unwrap();
    assert_eq!(
        provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap()
            .conversation_id
            .as_deref(),
        Some(THREAD),
    );
}

#[test]
fn providers_reject_indirect_or_shared_record_files() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let resume = f.resume_lease(&mut git);
    let (mut codex, _) = f.codex();
    let mut antigravity = f.antigravity();
    for (provider, folder) in [
        (&mut codex as &mut dyn SessionPort, "codex-sessions"),
        (&mut antigravity as &mut dyn SessionPort, "sessions"),
    ] {
        f.remember(provider, &mut git);
        let path = f.record_path(folder);
        let sibling = path.with_extension("sibling");
        let owned_bytes = fs::read(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));

        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        fs::hard_link(&path, &sibling).unwrap();
        assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));

        fs::remove_file(&path).unwrap();
        symlink(&sibling, &path).unwrap();
        assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));
        assert_eq!(fs::read(&sibling).unwrap(), owned_bytes);

        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert_session_error(provider.select(&resume, &f.workspace, BINARY_DIGEST, &mut git));
    }
}

#[test]
fn providers_refuse_a_world_readable_or_symlinked_state_directory() {
    let f = Fixture::new();
    let external = f.root.join("outside");
    fs::DirBuilder::new().mode(0o700).create(&external).unwrap();
    let (mut codex, _) = f.codex();
    let mut antigravity = f.antigravity();
    for (provider, folder) in [
        (&mut codex as &mut dyn SessionPort, "codex-sessions"),
        (&mut antigravity as &mut dyn SessionPort, "sessions"),
    ] {
        provider.prepare().unwrap();
        let directory = f.config.state_root.join(folder);
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert_session_error(provider.prepare());

        fs::remove_dir(&directory).unwrap();
        symlink(&external, &directory).unwrap();
        assert_session_error(provider.prepare());
        assert_eq!(fs::read_dir(&external).unwrap().count(), 0);
    }
}

#[test]
fn providers_preserve_the_existing_record_on_invalid_replacement() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let resume = f.resume_lease(&mut git);
    let (mut codex, _) = f.codex();
    let mut antigravity = f.antigravity();
    for (provider, folder) in [
        (&mut codex as &mut dyn SessionPort, "codex-sessions"),
        (&mut antigravity as &mut dyn SessionPort, "sessions"),
    ] {
        f.remember(provider, &mut git);
        let path = f.record_path(folder);
        let before = fs::read(&path).unwrap();
        let selected = provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap();
        assert_eq!(selected.conversation_id.as_deref(), Some(THREAD));
        assert_session_error(provider.remember(&selected, &f.workspace, OTHER_THREAD, &mut git));
        assert_session_error(provider.remember(&selected, &f.workspace, "malformed", &mut git));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}

#[test]
fn failed_record_rename_removes_temporary_state_and_leaves_the_target_intact() {
    let f = Fixture::new();
    let mut git = StrictGit::default();
    let (mut codex, _) = f.codex();
    let mut antigravity = f.antigravity();
    for (provider, folder) in [
        (&mut codex as &mut dyn SessionPort, "codex-sessions"),
        (&mut antigravity as &mut dyn SessionPort, "sessions"),
    ] {
        provider.prepare().unwrap();
        let selected = f.fresh(provider, &mut git);
        let path = f.record_path(folder);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("sentinel"), "preserve existing entry").unwrap();

        assert_session_error(provider.remember(&selected, &f.workspace, THREAD, &mut git));
        assert_session_error(provider.invalidate(&selected));
        assert_eq!(
            fs::read_to_string(path.join("sentinel")).unwrap(),
            "preserve existing entry"
        );
        let entries = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(entries, [path]);
    }
}

fn git_binding_steps(
    workspace: &WorkspaceLease,
) -> [(Vec<String>, Result<String, WorkerError>); 3] {
    [
        (
            ["rev-parse", "--path-format=absolute", "--git-common-dir"]
                .map(String::from)
                .to_vec(),
            Ok(format!("{}\n", workspace.repository.display())),
        ),
        (
            ["symbolic-ref", "--quiet", "HEAD"]
                .map(String::from)
                .to_vec(),
            Ok(format!(
                "refs/heads/{}\n",
                workspace.execution_branch.as_deref().unwrap()
            )),
        ),
        (
            ["rev-parse", "HEAD"].map(String::from).to_vec(),
            Ok(format!("{}\n", workspace.base_revision)),
        ),
    ]
}

#[test]
fn replay_requires_current_repository_branch_and_base_evidence() {
    let mut f = Fixture::new();
    f.workspace.source_repository = Some(f.root.join("source"));
    f.workspace.execution_branch = Some("feature/codex".into());
    let expected = git_binding_steps(&f.workspace);
    let mut git = StrictGit::bound(&f.workspace, expected.clone());
    let mut provider = f.antigravity();
    f.remember(&mut provider, &mut git);
    git.assert_complete();

    let mut git = StrictGit::bound(&f.workspace, expected.clone());
    let resume = f.resume_lease(&mut git);
    git.assert_complete();

    let mut git = StrictGit::bound(&f.workspace, expected.clone());
    let selected = provider
        .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
        .unwrap();
    git.assert_complete();
    assert_eq!(selected.conversation_id.as_deref(), Some(THREAD));

    let mut changed = expected.clone();
    changed[1].1 = Ok("refs/heads/another-branch\n".into());
    let mut git = StrictGit::bound(&f.workspace, changed);
    assert_eq!(
        provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap_err(),
        WorkerError::execution(
            "needs_reconcile",
            "The assigned feature branch or pinned base changed."
        ),
    );
    git.assert_complete();

    let (request, _) = expected[0].clone();
    let mut git = StrictGit::bound(
        &f.workspace,
        [(request, Err(WorkerError::Protocol("no Git".into())))],
    );
    assert_eq!(
        provider
            .select(&resume, &f.workspace, BINARY_DIGEST, &mut git)
            .unwrap_err(),
        WorkerError::execution(
            "needs_reconcile",
            "The task Git repository could not be verified."
        ),
    );
    git.assert_complete();
    assert_eq!(
        record(&f.record_path("sessions"))["conversation_id"],
        THREAD
    );
}
