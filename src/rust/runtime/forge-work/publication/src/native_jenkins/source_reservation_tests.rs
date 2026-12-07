//! Observable reservation and lease-fenced source publication.

use super::*;
use crate::publication::publication_clients::parent_environment;
use crate::worker::agent_branch::{
    branch_scope_for_branch, AgentBranchProvider, BranchError, BranchProviderPort,
};

fn reserved(branch: &str, branch_scope: &str, head: Option<&str>, reentrant: bool) -> Value {
    json!({
        "acquired": true,
        "branch_name": branch,
        "branch_scope": branch_scope,
        "reservation_epoch": RESERVATION_EPOCH,
        "head_commit_sha": head,
        "active_candidate_commit": head,
        "active_pr_url": Value::Null,
        "reentrant": reentrant,
    })
}

fn git_argv(repository: Option<&Path>, args: &[&str], network: bool) -> Vec<String> {
    let mut argv: Vec<String> = [
        "/usr/bin/git",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "commit.gpgSign=false",
        "-c",
        "credential.helper=",
    ]
    .into_iter()
    .map(str::to_string)
    .collect();
    if network {
        argv.push("-c".to_string());
        argv.push("credential.helper=/usr/bin/gh auth git-credential".to_string());
    }
    if let Some(repository) = repository {
        argv.push("-C".to_string());
        argv.push(repository.to_string_lossy().into_owned());
    }
    argv.extend(args.iter().copied().map(str::to_string));
    argv
}

struct GitStep {
    argv: Vec<String>,
    timeout: f64,
    stdout: Vec<u8>,
}

#[derive(Clone)]
struct ScriptedGit {
    steps: Arc<Mutex<VecDeque<GitStep>>>,
    executed: Arc<Mutex<Vec<Vec<String>>>>,
    env: Vec<(String, String)>,
}

impl ScriptedGit {
    fn new(env: Vec<(String, String)>) -> Self {
        Self {
            steps: Arc::new(Mutex::new(VecDeque::new())),
            executed: Arc::new(Mutex::new(Vec::new())),
            env,
        }
    }

    fn git(
        &self,
        repository: Option<&Path>,
        args: &[&str],
        network: bool,
        timeout: f64,
        stdout: &str,
    ) {
        self.steps.lock().unwrap().push_back(GitStep {
            argv: git_argv(repository, args, network),
            timeout,
            stdout: stdout.as_bytes().to_vec(),
        });
    }

    fn commands(&self) -> Vec<Vec<String>> {
        self.executed.lock().unwrap().clone()
    }

    fn complete(&self) {
        let steps = self.steps.lock().unwrap();
        assert!(
            steps.is_empty(),
            "unreached git command: {:?}",
            steps.front().map(|step| &step.argv)
        );
    }
}

impl CommandExecutor for ScriptedGit {
    fn execute(
        &mut self,
        argv: &[String],
        env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        assert!(cwd.is_none());
        assert!(data.is_none());
        assert_eq!(env, self.env.as_slice());
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected git command: {argv:?}"));
        assert_eq!(argv, step.argv.as_slice());
        assert_eq!(timeout_seconds, step.timeout);
        self.executed.lock().unwrap().push(step.argv);
        Ok(step.stdout)
    }
}

#[derive(Clone)]
struct ReservationScript {
    inner: Arc<Mutex<ReservationState>>,
}

struct ReservationState {
    branch: String,
    branch_scope: String,
    responses: VecDeque<Value>,
    acquires: usize,
}

impl ReservationScript {
    fn new(branch: String, branch_scope: String, responses: Vec<Value>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(ReservationState {
                branch,
                branch_scope,
                responses: VecDeque::from(responses),
                acquires: 0,
            })),
        }
    }

    fn acquires(&self) -> usize {
        self.inner.lock().unwrap().acquires
    }

    fn pending(&self) -> usize {
        self.inner.lock().unwrap().responses.len()
    }
}

impl BranchProviderPort for ReservationScript {
    fn agent_branch_acquire(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        branch_scope: &str,
        scope_kind: &str,
        scope_id: &str,
        root_task_id: &str,
        task_id: &str,
        review_id: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        let mut state = self.inner.lock().unwrap();
        assert_eq!(
            (
                project_alias,
                agent_profile,
                branch_name,
                branch_scope,
                scope_kind,
                scope_id,
                root_task_id,
                task_id,
                review_id,
                publication_id,
            ),
            (
                "homelab",
                "codex-primary",
                state.branch.as_str(),
                state.branch_scope.as_str(),
                "native_workflow",
                WORKFLOW,
                TASK,
                TASK,
                Some(REVIEW),
                None,
            )
        );
        state.acquires += 1;
        Ok(state
            .responses
            .pop_front()
            .expect("unexpected branch reservation"))
    }

    fn agent_branch_verify_owner(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _scope_kind: &str,
        _scope_id: &str,
        _expected_epoch: i64,
    ) -> Result<Value, BranchError> {
        panic!("unexpected reservation owner check")
    }

    fn agent_branch_get(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
    ) -> Result<Option<Value>, BranchError> {
        panic!("unexpected branch lookup")
    }

    fn agent_branch_record_publication(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _scope_kind: &str,
        _scope_id: &str,
        _expected_epoch: i64,
        _candidate_commit: Option<&str>,
        _pr_url: Option<&str>,
        _publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        panic!("unexpected reservation publication record")
    }

    fn agent_branch_upsert(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _branch_name: &str,
        _branch_scope: &str,
        _head_commit_sha: Option<&str>,
        _fetched_main_sha: Option<&str>,
        _fetched_main_at: Option<&str>,
        _sync_status: Option<&str>,
        _conflict_paths: Option<Vec<String>>,
        _cache_status: Option<&str>,
        _last_task_id: Option<&str>,
        _last_correlation_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        panic!("unexpected branch cache sync")
    }

    fn agent_branch_set_blocker(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _scope_kind: &str,
        _scope_id: &str,
        _expected_epoch: i64,
        _blocker: Option<&str>,
    ) -> Result<Value, BranchError> {
        panic!("unexpected reservation blocker")
    }

    fn agent_branch_release(
        &mut self,
        _project_alias: &str,
        _agent_profile: &str,
        _scope_kind: &str,
        _scope_id: &str,
        _expected_epoch: i64,
        _release_reason: &str,
        _remote_open_pr_confirmed_none: bool,
        _merge_commit: Option<&str>,
    ) -> Result<Value, BranchError> {
        panic!("unexpected reservation release")
    }
}

fn pushes(git: &ScriptedGit) -> Vec<Vec<String>> {
    git.commands()
        .into_iter()
        .filter(|argv| argv.iter().any(|arg| arg == "push"))
        .collect()
}

fn scripted_git(fixture: &SourceFixture) -> ScriptedGit {
    ScriptedGit::new(parent_environment(&fixture.life.owner.config))
}

#[test]
fn source_publication_binds_one_persistent_reservation_to_a_lease_fenced_push() {
    let mut fixture = SourceFixture::new();
    let (branch, branch_scope) = fixture.persistent_branch();
    let head = fixture.head.clone();
    let reservations = fixture.use_persistent_reservation(vec![
        reserved(&branch, &branch_scope, None, false),
        reserved(&branch, &branch_scope, Some(&head), true),
    ]);
    let git = scripted_git(&fixture);
    fixture.expect_clean(&git);
    fixture.expect_remote(&git, &branch, None);
    fixture.expect_lease_push(&git, &branch);
    fixture.expect_remote(&git, &branch, Some(&fixture.head));
    fixture.expect_clean(&git);
    fixture.expect_remote(&git, &branch, Some(&fixture.head));
    fixture.use_scripted_git(git.clone());
    fixture.set_renewals([true, true, true]);
    fixture.set_agent_event(EVENT, CORRELATION);
    fixture.set_agent_event(EVENT, CORRELATION);

    let first = fixture.run().unwrap();
    assert_eq!(first["version"], "forge-native-branch-v2");
    assert_eq!(first["branch"], branch);
    assert_eq!(first["agent_profile"], "codex-primary");
    assert_eq!(first["reservation_epoch"], RESERVATION_EPOCH);
    assert_eq!(first["candidate_commit"], fixture.head);
    assert_eq!(first["branch_publication_id"], REVIEW);
    assert_eq!(first["event_id"], EVENT);
    assert_eq!(
        first["scope"],
        json!({
            "owner_id": "fixture-owner",
            "project_alias": "homelab",
            "task_id": TASK,
            "attempt_id": ATTEMPT,
            "review_id": REVIEW,
            "workflow_id": WORKFLOW,
            "correlation_id": CORRELATION,
        })
    );
    let journal_bytes = std::fs::read(fixture.journal()).unwrap();
    let event_bytes = std::fs::read(fixture.event()).unwrap();
    let mut saved = first.clone();
    saved.as_object_mut().unwrap().remove("event_id");
    assert_eq!(
        read_json(&fixture.journal(), Some(effective_uid())).unwrap(),
        saved
    );
    assert_eq!(
        read_json(&fixture.event(), Some(effective_uid())).unwrap(),
        json!({"event_id": EVENT, "correlation_id": CORRELATION})
    );

    assert_eq!(fixture.run().unwrap(), first);
    assert_eq!(std::fs::read(fixture.journal()).unwrap(), journal_bytes);
    assert_eq!(std::fs::read(fixture.event()).unwrap(), event_bytes);
    git.complete();
    let push = pushes(&git);
    assert_eq!(push.len(), 1);
    assert!(push[0].contains(&format!("--force-with-lease=refs/heads/{branch}:")));
    assert!(push[0].contains(&format!("{}:refs/heads/{branch}", fixture.head)));
    assert_eq!(reservations.acquires(), 2);
    assert_eq!(reservations.pending(), 0);
    let trace = fixture.life.trace.lock().unwrap();
    assert_eq!(trace.renew_calls, 3);
    assert!(trace.renewals.is_empty());
    assert_eq!(trace.scope_acquisitions, 2);
    assert!(trace.branch_receipts.is_empty());
    assert!(trace.branch_events.is_empty());
    assert!(trace.agent_branch_events.is_empty());
    assert_eq!(trace.agent_branch_receipts, vec![saved.clone(), saved]);
}

#[test]
fn source_publication_rejects_an_unrelated_persistent_head_without_a_journal() {
    let mut fixture = SourceFixture::new();
    let (branch, branch_scope) = fixture.persistent_branch();
    let reservations =
        fixture.use_persistent_reservation(vec![reserved(&branch, &branch_scope, None, false)]);
    let git = scripted_git(&fixture);
    fixture.expect_clean(&git);
    fixture.expect_remote(&git, &branch, Some(UNRELATED_HEAD));
    fixture.use_scripted_git(git.clone());
    fixture.set_renewals([true]);

    assert_eq!(
        fixture.run().unwrap_err().code(),
        "native_branch_identity_changed"
    );
    assert!(!fixture.journal().exists());
    assert!(!fixture.event().exists());
    git.complete();
    assert!(pushes(&git).is_empty());
    assert!(git
        .commands()
        .iter()
        .any(|argv| argv.iter().any(|arg| arg == "ls-remote")));
    assert_eq!(reservations.acquires(), 1);
    assert_eq!(reservations.pending(), 0);
    let trace = fixture.life.trace.lock().unwrap();
    assert_eq!(trace.renew_calls, 1);
    assert!(trace.renewals.is_empty());
    assert_eq!(trace.scope_acquisitions, 1);
    assert!(trace.branch_receipts.is_empty());
    assert!(trace.agent_branch_receipts.is_empty());
    assert!(trace.branch_events.is_empty());
    assert!(trace.agent_branch_events.is_empty());
}

#[test]
fn source_publication_rejects_a_reservation_owned_by_another_workflow() {
    let mut fixture = SourceFixture::new();
    let reservations = fixture.use_persistent_reservation(vec![json!({
        "acquired": false,
        "active_scope_kind": "native_workflow",
        "active_scope_id": "10000000-0000-4000-8000-000000000009",
        "active_task_id": TASK,
        "reservation_epoch": 4,
    })]);
    let git = scripted_git(&fixture);
    fixture.expect_clean(&git);
    fixture.use_scripted_git(git.clone());
    fixture.set_renewals([true]);

    assert_eq!(
        fixture.run().unwrap_err().code(),
        "branch_ownership_conflict"
    );
    assert!(!fixture.journal().exists());
    assert!(!fixture.event().exists());
    git.complete();
    assert_eq!(git.commands().len(), 2);
    assert!(pushes(&git).is_empty());
    assert!(git
        .commands()
        .iter()
        .all(|argv| !argv.iter().any(|arg| arg == "ls-remote" || arg == "push")));
    assert_eq!(reservations.acquires(), 1);
    assert_eq!(reservations.pending(), 0);
    let trace = fixture.life.trace.lock().unwrap();
    assert_eq!(trace.renew_calls, 1);
    assert!(trace.renewals.is_empty());
    assert_eq!(trace.scope_acquisitions, 1);
    assert!(trace.branch_receipts.is_empty());
    assert!(trace.agent_branch_receipts.is_empty());
}

impl SourceFixture {
    fn set_agent_event(&self, id: &str, correlation: &str) {
        self.life
            .trace
            .lock()
            .unwrap()
            .agent_branch_events
            .push_back(json!({
                "event_id": id, "correlation_id": correlation,
            }));
    }

    fn persistent_branch(&self) -> (String, String) {
        let branch = self
            .life
            .owner
            .config
            .resolved_branch_policy()
            .unwrap()
            .resolve_branch("homelab", "codex-primary", false)
            .unwrap();
        let branch_scope = branch_scope_for_branch(&branch).unwrap();
        (branch, branch_scope)
    }

    fn use_persistent_reservation(&mut self, responses: Vec<Value>) -> ReservationScript {
        let (branch, branch_scope) = self.persistent_branch();
        let script = ReservationScript::new(branch, branch_scope, responses);
        let policy = self.life.owner.config.resolved_branch_policy().unwrap();
        self.life.owner.branch_provider =
            Some(Box::new(AgentBranchProvider::new(policy, script.clone()))
                as Box<
                    dyn crate::publication::native_jenkins::BranchProviderObject,
                >);
        self.job["agent_profile"] = json!("codex-primary");
        script
    }

    fn use_scripted_git(&mut self, git: ScriptedGit) {
        let remote = self.remote.to_string_lossy().into_owned();
        let config = self.life.owner.config.clone();
        self.life.owner.git = GitRepositoryProvider::new(
            config,
            Box::new(git),
            Some(Box::new(move |alias| {
                assert_eq!(alias, "homelab");
                remote.clone()
            })),
            None,
        );
    }

    fn expect_clean(&self, git: &ScriptedGit) {
        git.git(
            Some(&self.repository),
            &["rev-parse", "HEAD"],
            false,
            60.0,
            &format!("{}\n", self.head),
        );
        git.git(
            Some(&self.repository),
            &["status", "--porcelain", "--untracked-files=all"],
            false,
            60.0,
            "",
        );
    }

    fn expect_remote(&self, git: &ScriptedGit, branch: &str, head: Option<&str>) {
        let reference = format!("refs/heads/{branch}");
        let remote = self.remote.to_string_lossy().into_owned();
        let body = head
            .map(|head| format!("{head}\t{reference}\n"))
            .unwrap_or_default();
        git.git(
            None,
            &["ls-remote", "--heads", "--", &remote, &reference],
            true,
            60.0,
            &body,
        );
    }

    fn expect_lease_push(&self, git: &ScriptedGit, branch: &str) {
        self.expect_clean(git);
        let remote = self.remote.to_string_lossy().into_owned();
        let lease = format!("--force-with-lease=refs/heads/{branch}:");
        let update = format!("{}:refs/heads/{branch}", self.head);
        git.git(
            Some(&self.repository),
            &["push", "--quiet", &lease, "--", &remote, &update],
            true,
            120.0,
            "",
        );
    }
}
