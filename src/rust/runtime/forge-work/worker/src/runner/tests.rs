use super::*;
use crate::worker::cli_argv::validate_codex_argv;
use crate::worker::contexts::sha256_hex;
use crate::worker::ports_runtime::RunnerPort;
use crate::worker::types::{CliOutcome, Invocation, SessionSelection, StopProof};
use crate::worker::workspace::WorkspaceLease;
use forge_clients::process::{
    EnvPolicy, ExitStatus, MemoryProcessSession, ProcessError, StreamEvent, StreamKind,
};
use serde_json::json;
use std::cell::RefCell;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::rc::Rc;

const ATTEMPT: &str = "22222222-2222-2222-2222-222222222222";
const WARM: &str = "77777777-7777-4777-8777-777777777777";
const NEW: &str = "88888888-8888-4888-8888-888888888888";

#[derive(Default)]
struct Calls {
    launches: Vec<Vec<String>>,
    stops: Vec<String>,
    sessions: Vec<&'static str>,
    remembered: Vec<String>,
    diagnostics: Vec<serde_json::Value>,
}

struct NoGit;

impl GitRunner for NoGit {
    fn git(&mut self, _: &Path, args: &[&str]) -> Result<String, WorkerError> {
        panic!("unexpected git command: {args:?}");
    }
}

struct Supervisor {
    calls: Rc<RefCell<Calls>>,
    stopped: bool,
}

impl SupervisorPort for Supervisor {
    fn enforces_coding_sandbox(&self) -> bool {
        false
    }

    fn argv(&mut self, lease: &Lease, invocation: &Invocation) -> Result<Vec<String>, WorkerError> {
        if invocation.backend == "codex" {
            validate_codex_argv(lease, invocation)?;
        }
        self.calls
            .borrow_mut()
            .launches
            .push(invocation.argv.clone());
        Ok(invocation.argv.clone())
    }

    fn proof(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        panic!("unexpected standalone proof request for {unit}");
    }

    fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        self.calls.borrow_mut().stops.push(unit.into());
        Ok(StopProof {
            unit_name: unit.into(),
            scope_stopped: self.stopped,
            source: "fixture".into(),
            checked_at: "2026-12-03T00:00:00Z".into(),
        })
    }
}

struct Sessions {
    calls: Rc<RefCell<Calls>>,
    fail_select: bool,
}

impl SessionPort for Sessions {
    fn prepare(&mut self) -> Result<(), WorkerError> {
        self.calls.borrow_mut().sessions.push("prepare");
        Ok(())
    }

    fn select(
        &mut self,
        lease: &Lease,
        workspace: &WorkspaceLease,
        sha256: &str,
        _: &mut dyn GitRunner,
    ) -> Result<SessionSelection, WorkerError> {
        self.calls.borrow_mut().sessions.push("select");
        assert_eq!(lease.task_id, workspace.task_id);
        assert_eq!(sha256, sha256_hex(b"fixture coding executable"));
        if self.fail_select {
            return Err(WorkerError::Session(
                "Antigravity continuation metadata could not be verified.".into(),
            ));
        }
        Ok(SessionSelection {
            task_id: lease.task_id.clone(),
            identity: "fixture".into(),
            attempt_id: lease.attempt_id.clone(),
            conversation_id: Some(WARM.into()),
        })
    }

    fn invalidate(&mut self, selection: &SessionSelection) -> Result<(), WorkerError> {
        assert_eq!(selection.conversation_id.as_deref(), Some(WARM));
        self.calls.borrow_mut().sessions.push("invalidate");
        Ok(())
    }

    fn remember(
        &mut self,
        _: &SessionSelection,
        _: &WorkspaceLease,
        conversation_id: &str,
        _: &mut dyn GitRunner,
    ) -> Result<(), WorkerError> {
        let mut calls = self.calls.borrow_mut();
        calls.sessions.push("remember");
        calls.remembered.push(conversation_id.into());
        Ok(())
    }
}

struct Diagnostics(Rc<RefCell<Calls>>);

impl TransportDiagnosticPort for Diagnostics {
    fn report(&mut self, lease: &Lease, diagnostic: &serde_json::Value) {
        assert_eq!(lease.attempt_id, ATTEMPT);
        self.0.borrow_mut().diagnostics.push(diagnostic.clone());
    }
}

struct Fixture {
    root: PathBuf,
    binary: PathBuf,
    config: WorkerConfig,
    lease: Lease,
    workspace: WorkspaceLease,
    process: MemoryProcessSession,
    calls: Rc<RefCell<Calls>>,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("forge-runner-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let binary = root.join("codex");
        std::fs::write(&binary, b"fixture coding executable").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let workspace_path = root.join("workspaces/task");
        std::fs::create_dir_all(&workspace_path).unwrap();
        std::fs::write(workspace_path.join("source.txt"), "initial source").unwrap();
        let repository = root.join("source");
        let config = crate::worker::config::parse_config(&json!({
            "worker_id": "worker-fixture",
            "owner": "forge",
            "database": {"host": root.join("database"), "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
            "account": {"user": "forgeqa", "uid": 1001, "gid": 1001, "home": root.join("home")},
            "workspace_root": root.join("workspaces"),
            "state_root": root.join("state"),
            "projects": {"homelab": repository},
            "profiles": {"codex-author": {"backend": "codex", "model": "fixture-model", "modes": ["plan", "implement", "review"]}},
            "binaries": {"codex": binary},
            "allow_implement": true
        })).unwrap();
        let lease = Lease {
            task_id: "11111111-1111-1111-1111-111111111111".into(),
            project_alias: "homelab".into(),
            base_revision: "a".repeat(40),
            mode: "plan".into(),
            agent_profile: "codex-author".into(),
            prompt: "Implement the verified fixture behavior".into(),
            acceptance_criteria: "Preserve the caller contract".into(),
            recipe: json!({
                "version": 2,
                "backend": "codex",
                "model": "fixture-model",
                "resource_profile": config.resource_profile,
                "mode": "plan",
                "generation_token_limit": null,
                "policy_digest": config.policy_digest()
            }),
            attempt_id: ATTEMPT.into(),
            attempt_token: "33333333-3333-3333-3333-333333333333".into(),
            worker_id: config.worker_id.clone(),
            incarnation: "44444444-4444-4444-4444-444444444444".into(),
            lease_expires_at: "2026-12-03T00:00:00Z".into(),
            deadline_at: "2026-12-03T00:00:00Z".into(),
            unit_name: crate::worker::supervisor::unit_name(ATTEMPT).unwrap(),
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
        let workspace = WorkspaceLease {
            git_directory: workspace_path.join(".git"),
            path: workspace_path,
            repository,
            task_id: lease.task_id.clone(),
            base_revision: lease.base_revision.clone(),
            source_repository: None,
            execution_branch: None,
        };
        Self {
            root,
            binary,
            config,
            lease,
            workspace,
            process: MemoryProcessSession::new(),
            calls: Rc::new(RefCell::new(Calls::default())),
        }
    }

    fn sessions(&self, fail_select: bool) -> Box<dyn SessionPort> {
        Box::new(Sessions {
            calls: self.calls.clone(),
            fail_select,
        })
    }

    fn runner(&self, stopped: bool, warm: bool) -> CommandRunnerProvider {
        self.runner_with_sessions(stopped, None, warm.then(|| self.sessions(false)))
    }

    fn runner_with_sessions(
        &self,
        stopped: bool,
        sessions: Option<Box<dyn SessionPort>>,
        codex_sessions: Option<Box<dyn SessionPort>>,
    ) -> CommandRunnerProvider {
        let mut runner = CommandRunnerProvider::new(
            self.config.clone(),
            Box::new(Supervisor {
                calls: self.calls.clone(),
                stopped,
            }),
            sessions,
            codex_sessions,
            Some(Box::new(Diagnostics(self.calls.clone()))),
            None,
            Box::new(NoGit),
        )
        .unwrap();
        runner.process_sessions = Box::new(self.process.clone());
        runner
    }

    fn run(
        &self,
        runner: &mut CommandRunnerProvider,
        callbacks: RunCallbacks,
        stop: &StopFlag,
    ) -> CliOutcome {
        RunnerPort::run(
            runner,
            &self.lease,
            &self.workspace,
            callbacks,
            stop,
            &InvocationContexts::default(),
        )
        .unwrap()
    }

    fn emit(&self, stream: StreamKind, payload: Vec<u8>, code: i32) {
        self.process.push_session(
            vec![
                (stream, StreamEvent::Chunk(payload)),
                (StreamKind::Stdout, StreamEvent::Eof),
                (StreamKind::Stderr, StreamEvent::Eof),
            ],
            ExitStatus::Exited(code),
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn complete(thread: &str) -> Vec<u8> {
    [
        json!({"type":"thread.started","thread_id":thread}),
        json!({"type":"item.completed","item":{"type":"agent_message","text":"observable result"}}),
        json!({"type":"turn.completed","usage":{"input_tokens":21,"output_tokens":5}}),
    ]
    .iter()
    .map(|record| format!("{record}\n"))
    .collect::<String>()
    .into_bytes()
}

#[test]
fn prepare_pins_the_executable_and_invocation_rechecks_recipe_and_binary() {
    let mut f = Fixture::new();
    let mut runner = f.runner(true, false);
    RunnerPort::prepare(&mut runner).unwrap();
    let invocation = runner
        .invocation(
            &f.lease,
            &f.workspace,
            false,
            &InvocationContexts::default(),
        )
        .unwrap();
    assert_eq!(invocation.backend, "codex");
    assert_eq!(invocation.cwd, f.workspace.path);
    assert_eq!(invocation.argv[0], f.binary.to_str().unwrap());
    assert!(invocation
        .argv
        .windows(2)
        .any(|pair| pair == ["--sandbox", "read-only"]));
    let stdin = String::from_utf8(invocation.stdin).unwrap();
    assert!(stdin.contains(&f.lease.prompt));
    assert!(stdin.contains(&f.lease.acceptance_criteria));
    assert!(invocation.scratch.join("cargo-home").is_dir());

    f.lease.recipe["policy_digest"] = json!("stale");
    let stale = runner
        .invocation(
            &f.lease,
            &f.workspace,
            false,
            &InvocationContexts::default(),
        )
        .unwrap_err();
    assert_eq!(
        error_outcome(&stale).1,
        "Assignment execution policy is unavailable or changed."
    );
    f.lease.recipe["policy_digest"] = json!(f.config.policy_digest());
    std::fs::write(&f.binary, b"changed executable").unwrap();
    let changed = runner
        .invocation(
            &f.lease,
            &f.workspace,
            false,
            &InvocationContexts::default(),
        )
        .unwrap_err();
    assert_eq!(
        error_outcome(&changed).1,
        "Configured coding program changed after worker startup."
    );
    assert!(f.process.recorded_spawns().is_empty());
}

#[test]
fn startup_rejects_a_non_executable_coding_program() {
    let f = Fixture::new();
    std::fs::set_permissions(&f.binary, std::fs::Permissions::from_mode(0o600)).unwrap();
    let error = RunnerPort::prepare(&mut f.runner(true, false)).unwrap_err();
    assert!(
        matches!(error, WorkerError::Protocol(message) if message == "Configured coding program is not executable")
    );
    assert!(f.process.recorded_spawns().is_empty());
}

#[test]
fn invocation_freezes_the_bound_plan_and_checks_its_content_digest() {
    let mut f = Fixture::new();
    f.lease.mode = "implement".into();
    f.lease.recipe["mode"] = json!("implement");
    f.lease.plan_decision_id = Some("decision-fixture".into());
    let plan = "Only the reviewed workspace change is authorized.";
    let mut contexts = InvocationContexts {
        plan: Some(json!({
            "decision_id": "decision-fixture",
            "decision": "resume",
            "note": "",
            "text": plan,
            "plan_sha256": "stale",
            "plan_attempt_id": "66666666-6666-6666-6666-666666666666"
        })),
        ..Default::default()
    };
    let mut runner = f.runner(true, false);
    runner.prepare().unwrap();
    let rejected = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap_err();
    assert_eq!(
        error_outcome(&rejected).1,
        "The saved plan does not match the admitted decision."
    );

    contexts.plan.as_mut().unwrap()["plan_sha256"] = json!(sha256_hex(plan.as_bytes()));
    let invocation = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap();
    assert!(invocation.implement);
    assert!(invocation
        .argv
        .windows(2)
        .any(|pair| pair == ["--sandbox", "workspace-write"]));
    let staged = invocation.plan_file.unwrap();
    assert_eq!(staged.file_name().unwrap(), "approved-plan.md");
    assert_eq!(std::fs::read_to_string(&staged).unwrap(), plan);
    assert_eq!(
        staged.metadata().unwrap().permissions().mode() & 0o777,
        0o400
    );
    assert!(String::from_utf8(invocation.stdin)
        .unwrap()
        .contains("/run/forge-coding-attempt/approved-plan.md"));

    let replay = runner
        .invocation(&f.lease, &f.workspace, false, &contexts)
        .unwrap_err();
    assert_eq!(error_outcome(&replay).0, "needs_reconcile");
    assert_eq!(std::fs::read_to_string(staged).unwrap(), plan);
    assert!(f.calls.borrow().launches.is_empty());
}

#[test]
fn runs_the_approved_process_and_returns_the_result_usage_and_conversation() {
    let f = Fixture::new();
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    f.emit(StreamKind::Stdout, complete(WARM), 0);
    let activity = Rc::new(std::cell::Cell::new(0));
    let callbacks = RunCallbacks {
        report_activity: Some(Box::new({
            let activity = activity.clone();
            move || activity.set(activity.get() + 1)
        })),
        ..Default::default()
    };
    let outcome = f.run(&mut runner, callbacks, &StopFlag::new());
    assert_eq!(outcome.status, "awaiting_review");
    assert_eq!(outcome.text, "observable result");
    assert_eq!(outcome.conversation_id.as_deref(), Some(WARM));
    assert_eq!(
        outcome.usage,
        Some(json!({"input_tokens":21,"output_tokens":5}))
    );
    assert!(outcome.stop_proof.scope_stopped);
    assert!(!outcome.fresh_session);
    assert_eq!(activity.get(), 1);
    let calls = f.calls.borrow();
    assert_eq!(
        calls.sessions,
        ["prepare", "select", "invalidate", "remember"]
    );
    assert_eq!(calls.remembered, [WARM]);
    assert_eq!(calls.stops, [f.lease.unit_name.as_str()]);
    let spawns = f.process.recorded_spawns();
    assert_eq!(spawns.len(), 1);
    assert_eq!(spawns[0].argv, calls.launches[0]);
    assert!(spawns[0].piped_stdin);
    assert!(
        matches!(&spawns[0].env, EnvPolicy::Cleared { retain, set } if retain.is_empty()
        && set.get("PATH").map(String::as_str) == Some("/usr/bin:/bin"))
    );
    assert!(spawns[0].credentials.is_none());
}

#[test]
fn prelaunch_cancellation_preserves_the_cached_conversation() {
    let f = Fixture::new();
    let mut runner = f.runner(true, true);
    runner.prepare().unwrap();
    let stop = StopFlag::new();
    stop.set();
    let outcome = f.run(&mut runner, RunCallbacks::default(), &stop);
    assert_eq!(outcome.status, "cancelled");
    assert!(outcome.text.is_empty());
    assert!(outcome.stop_proof.scope_stopped);
    let calls = f.calls.borrow();
    assert_eq!(calls.sessions, ["prepare", "select"]);
    assert_eq!(calls.stops, [f.lease.unit_name.as_str()]);
    assert!(calls.launches.is_empty());
    assert!(f.process.recorded_spawns().is_empty());
}

#[test]
fn spawn_failure_and_unproved_scope_stop_produce_distinct_outcomes() {
    for (verified, expected) in [(true, "failed"), (false, "needs_reconcile")] {
        let f = Fixture::new();
        let mut runner = f.runner(verified, false);
        runner.prepare().unwrap();
        f.process.push_error(ProcessError::SpawnFailed {
            program: f.binary.display().to_string(),
            message: "fixture spawn refusal".into(),
        });
        let outcome = f.run(&mut runner, RunCallbacks::default(), &StopFlag::new());
        assert_eq!(outcome.status, expected);
        assert_eq!(outcome.stop_proof.scope_stopped, verified);
        assert!(outcome.text.is_empty());
        assert_eq!(f.process.recorded_spawns().len(), 1);
        assert_eq!(f.calls.borrow().stops, [f.lease.unit_name.as_str()]);
    }
}

#[test]
fn malformed_or_incomplete_output_cannot_create_a_reviewable_result() {
    for (payload, diagnostic_count, summary) in [
        (b"{\"type\":\"error\",\"type\":\"other\"}\n".as_slice(), 1, "The coding agent returned malformed machine output."),
        (b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"partial\"}}\n".as_slice(), 0, "Agent returned no coherent nonempty final response."),
    ] {
        let f = Fixture::new();
        let mut runner = f.runner(true, false);
        runner.prepare().unwrap();
        f.emit(StreamKind::Stdout, payload.to_vec(), 0);
        let outcome = f.run(&mut runner, RunCallbacks::default(), &StopFlag::new());
        assert_eq!(outcome.status, "failed");
        assert_eq!(outcome.summary, summary);
        assert!(outcome.text.is_empty());
        let calls = f.calls.borrow();
        assert_eq!(calls.diagnostics.len(), diagnostic_count);
        assert!(calls.remembered.is_empty());
        assert!(calls.stops.iter().all(|unit| unit == &f.lease.unit_name));
    }
}

#[test]
fn a_stale_conversation_can_fall_back_to_one_fresh_invocation() {
    for new_process_succeeds in [true, false] {
        let f = Fixture::new();
        let mut runner = f.runner(true, true);
        runner.prepare().unwrap();
        let stale = b"{\"type\":\"error\",\"message\":\"thread not found\"}\n";
        f.emit(StreamKind::Stdout, stale.to_vec(), 1);
        if new_process_succeeds {
            f.emit(StreamKind::Stdout, complete(NEW), 0);
        } else {
            f.emit(StreamKind::Stdout, stale.to_vec(), 1);
        }
        let outcome = f.run(&mut runner, RunCallbacks::default(), &StopFlag::new());
        let calls = f.calls.borrow();
        assert_eq!(calls.launches.len(), 2);
        assert!(calls.launches[0]
            .iter()
            .any(|argument| argument == "resume"));
        assert!(calls.launches[0].iter().any(|argument| argument == WARM));
        assert!(!calls.launches[1]
            .iter()
            .any(|argument| argument == "resume"));
        assert_eq!(calls.stops, [f.lease.unit_name.as_str(); 2]);
        assert!(outcome.fresh_session);
        if new_process_succeeds {
            assert_eq!(outcome.status, "awaiting_review");
            assert_eq!(outcome.conversation_id.as_deref(), Some(NEW));
            assert_eq!(calls.remembered, [NEW]);
        } else {
            assert_eq!(outcome.status, "failed");
            assert!(calls.remembered.is_empty());
        }
    }
}

#[test]
fn stale_fallback_requires_no_work_no_blocked_diagnostic_and_a_stopped_scope() {
    for (stopped, payload, expected) in [
        (
            true,
            "{\"type\":\"turn.started\"}\n{\"type\":\"error\",\"message\":\"thread not found\"}\n",
            "failed",
        ),
        (
            true,
            "{\"type\":\"error\",\"message\":\"thread not found: unauthorized\"}\n",
            "blocked_auth",
        ),
        (
            false,
            "{\"type\":\"error\",\"message\":\"thread not found\"}\n",
            "needs_reconcile",
        ),
    ] {
        let f = Fixture::new();
        let mut runner = f.runner(stopped, true);
        runner.prepare().unwrap();
        f.emit(StreamKind::Stdout, payload.as_bytes().to_vec(), 1);
        let outcome = f.run(&mut runner, RunCallbacks::default(), &StopFlag::new());
        assert_eq!(outcome.status, expected);
        assert_eq!(f.process.recorded_spawns().len(), 1);
        assert!(f.calls.borrow().remembered.is_empty());
        assert!(!outcome.fresh_session);
    }
}

#[path = "behavior_test.rs"]
mod behavior;

#[path = "context_test.rs"]
mod context;
