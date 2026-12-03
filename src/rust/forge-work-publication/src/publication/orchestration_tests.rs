use super::{config, job};
use crate::publication::{PublicationClaimPort, PublicationWorker};
use crate::publication_clients::{
    CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider, ProviderError,
    PublicationError, PublicationResult,
};
use forge_work_worker::agent_branch::{
    branch_scope_for_branch, AgentBranchProvider, BranchError, BranchProviderPort,
    EPHEMERAL_BRANCH_POLICY, PERSISTENT_BRANCH_POLICY,
};
use forge_work_worker::review_candidate::ReviewedCandidateProvider;
use forge_work_worker::review_job::{gate_manifest_sha256, gate_source_digest};
use forge_work_worker::review_ports::{
    ChecksPort, ReviewError, ReviewSnapshot, SnapshotPort, VerificationFailure,
    VerificationReportData,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const REPOSITORY: &str = "roachmaster/homelab";
const REMOTE: &str = "https://github.com/roachmaster/homelab.git";
const PR: &str = "https://github.com/roachmaster/homelab/pull/17";
const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const PREVIOUS: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

struct Scratch(PathBuf);

impl Scratch {
    fn create() -> Self {
        let path =
            std::env::temp_dir().join(format!("forge-publication-worker-{}", Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct CommandStep {
    command: Vec<String>,
    input: Option<Value>,
    response: PublicationResult<Vec<u8>>,
}

#[derive(Clone, Default)]
struct Commands(Arc<Mutex<VecDeque<CommandStep>>>);

impl Commands {
    fn expect(&self, command: Vec<String>, response: PublicationResult<Vec<u8>>) {
        self.0.lock().unwrap().push_back(CommandStep {
            command,
            input: None,
            response,
        });
    }

    fn git(&self, path: Option<&Path>, args: &[&str], response: impl Into<Vec<u8>>) {
        let mut command = vec!["/usr/bin/git".to_string()];
        if let Some(path) = path {
            command.extend(["-C".to_string(), path.to_string_lossy().into_owned()]);
        }
        command.extend(args.iter().map(|arg| (*arg).to_string()));
        self.expect(command, Ok(response.into()));
    }

    fn gh(
        &self,
        method: &str,
        path: &str,
        input: Option<Value>,
        response: PublicationResult<Vec<u8>>,
    ) {
        self.0.lock().unwrap().push_back(CommandStep {
            command: vec![
                "/usr/bin/gh".to_string(),
                method.to_string(),
                path.to_string(),
            ],
            input,
            response,
        });
    }

    fn complete(&self) {
        let steps = self.0.lock().unwrap();
        assert!(
            steps.is_empty(),
            "expected command was not reached: {:?}",
            steps.front().map(|step| &step.command)
        );
    }
}

impl CommandExecutor for Commands {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        assert!(cwd.is_none());
        let actual = match argv[0].as_str() {
            "/usr/bin/git" => {
                assert_eq!(
                    &argv[1..9],
                    [
                        "-c",
                        "core.hooksPath=/dev/null",
                        "-c",
                        "core.fsmonitor=false",
                        "-c",
                        "commit.gpgSign=false",
                        "-c",
                        "credential.helper=",
                    ]
                );
                let args = if argv.get(9).map(String::as_str) == Some("-c") {
                    assert_eq!(
                        argv[10],
                        "credential.helper=/usr/bin/gh auth git-credential"
                    );
                    &argv[11..]
                } else {
                    &argv[9..]
                };
                std::iter::once(argv[0].clone())
                    .chain(args.iter().cloned())
                    .collect()
            }
            "/usr/bin/gh" => {
                assert_eq!(&argv[1..5], ["api", "--hostname", "github.com", "--method"]);
                assert_eq!(
                    &argv[6..8],
                    ["--header", "Accept: application/vnd.github+json"]
                );
                if data.is_some() {
                    assert_eq!(&argv[9..], ["--input", "-"]);
                } else {
                    assert_eq!(argv.len(), 9);
                }
                vec![argv[0].clone(), argv[5].clone(), argv[8].clone()]
            }
            program => panic!("unexpected publication command {program}"),
        };
        let step = self.0.lock().unwrap().pop_front().unwrap_or_else(|| {
            panic!("unexpected publication command: {argv:?}");
        });
        assert_eq!(step.command, actual);
        match (step.input, data) {
            (None, None) => {}
            (Some(fields), Some(body)) => {
                let payload: Value = serde_json::from_slice(body).unwrap();
                for (key, value) in fields.as_object().unwrap() {
                    assert_eq!(&payload[key], value, "wrong PR input {key}");
                }
                assert!(payload["title"]
                    .as_str()
                    .unwrap()
                    .starts_with("Forge implementation "));
                assert!(payload["body"].as_str().unwrap().contains(HEAD));
            }
            _ => panic!("unexpected publication command input"),
        }
        step.response
    }
}

#[derive(Debug, PartialEq)]
struct Receipt {
    status: String,
    summary: String,
    branch: Option<String>,
    head: Option<String>,
    url: Option<String>,
}

#[derive(Default)]
struct ClaimStore {
    pending: Mutex<Option<Value>>,
    claims: Mutex<Vec<String>>,
    receipts: Mutex<Vec<Receipt>>,
    lose_after_publishing: bool,
    persistent: bool,
    rejected_finishes: Mutex<Vec<String>>,
}

impl PublicationClaimPort for ClaimStore {
    fn publication_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        assert!(!self.persistent);
        self.claims.lock().unwrap().push(worker_id.to_string());
        Ok(self.pending.lock().unwrap().take())
    }

    fn publication_claim_for_branch_policy(
        &self,
        worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        assert!(self.persistent);
        self.claims
            .lock()
            .unwrap()
            .push(format!("persistent:{worker_id}"));
        Ok(self.pending.lock().unwrap().take())
    }

    fn review_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        panic!("unexpected review claim")
    }

    fn review_claim_for_branch_policy(
        &self,
        _worker_id: &str,
    ) -> Result<Option<Value>, ProviderError> {
        panic!("unexpected persistent review claim")
    }

    fn merge_claim(&self, _worker_id: &str) -> Result<Option<Value>, ProviderError> {
        panic!("unexpected merge claim")
    }

    fn publication_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        assert_eq!(job["lease_token"], super::job()["lease_token"]);
        Ok(!self.lose_after_publishing || self.receipts.lock().unwrap().is_empty())
    }

    fn publication_finish(
        &self,
        job: &Value,
        status: &str,
        summary: &str,
        branch: Option<&str>,
        commit_sha: Option<&str>,
        pr_url: Option<&str>,
    ) -> Result<Value, ProviderError> {
        for key in ["lease_token", "publication_id", "task_id", "review_id"] {
            assert_eq!(job[key], super::job()[key]);
        }
        let mut receipts = self.receipts.lock().unwrap();
        if self.lose_after_publishing && !receipts.is_empty() {
            self.rejected_finishes
                .lock()
                .unwrap()
                .push(status.to_string());
            return Ok(Value::Null);
        }
        receipts.push(Receipt {
            status: status.to_string(),
            summary: summary.to_string(),
            branch: branch.map(str::to_string),
            head: commit_sha.map(str::to_string),
            url: pr_url.map(str::to_string),
        });
        Ok(json!({"status": status}))
    }
}

#[derive(Default)]
struct ReviewedOnly {
    quiesced: Arc<Mutex<Vec<Value>>>,
    denied: bool,
}

impl ChecksPort for ReviewedOnly {
    fn quiesce(&mut self, job: &Value) -> Result<(), ReviewError> {
        self.quiesced.lock().unwrap().push(job.clone());
        if self.denied {
            return Err(ReviewError::code("verification_scope_active"));
        }
        Ok(())
    }

    fn run(
        &mut self,
        _job: &Value,
        _repo: &Path,
        _lost: &AtomicBool,
    ) -> Result<VerificationReportData, VerificationFailure> {
        panic!("publication must consume the independently reviewed candidate")
    }
}

struct NoSnapshot;

impl SnapshotPort for NoSnapshot {
    fn create(&mut self, _job: &Value) -> Result<ReviewSnapshot, ReviewError> {
        panic!("publication must not take a new snapshot")
    }
}

struct WorkerFixture {
    _scratch: Scratch,
    worker: PublicationWorker,
    store: Arc<ClaimStore>,
    commands: Commands,
    quiesced: Arc<Mutex<Vec<Value>>>,
    job: Value,
    repository: PathBuf,
    branch: String,
}

impl WorkerFixture {
    fn new() -> Self {
        Self::configured(ClaimStore::default(), ReviewedOnly::default())
    }

    fn configured(store: ClaimStore, checks: ReviewedOnly) -> Self {
        Self::configured_for_branch(store, checks, None)
    }

    fn persistent(branch_store: BranchStore) -> Self {
        let claims = ClaimStore {
            persistent: true,
            ..ClaimStore::default()
        };
        Self::configured_for_branch(claims, ReviewedOnly::default(), Some(branch_store))
    }

    fn configured_for_branch(
        store: ClaimStore,
        checks: ReviewedOnly,
        branch_store: Option<BranchStore>,
    ) -> Self {
        let scratch = Scratch::create();
        let mut config = config();
        config.worker.state_root = scratch.0.clone();
        config.branch_policy = EPHEMERAL_BRANCH_POLICY.to_string();
        if branch_store.is_some() {
            config.branch_policy = PERSISTENT_BRANCH_POLICY.to_string();
            config.agent_branches.insert(
                "homelab".to_string(),
                BTreeMap::from([(PROFILE.to_string(), PERSISTENT_BRANCH.to_string())]),
            );
        }
        let provider = || {
            branch_store.as_ref().map(|store| {
                AgentBranchProvider::new(config.resolved_branch_policy().unwrap(), store.clone())
            })
        };
        let state_root = config.state_root();
        let commands = Commands::default();
        let git = || {
            GitRepositoryProvider::new(
                config.clone(),
                Box::new(commands.clone()),
                None,
                provider().map(|provider| {
                    Box::new(provider) as Box<dyn crate::publication_clients::PublicationBranchPort>
                }),
            )
        };
        let mut candidates = ReviewedCandidateProvider::new(
            state_root.clone(),
            json!(config.checks),
            json!(config.required_hosted_checks),
            config.jenkins_verification_profile.clone(),
            config.worker.projects.iter().cloned().collect(),
            Box::new(git()),
            None,
        );
        let mut job = job();
        if branch_store.is_some() {
            job["agent_profile"] = json!(PROFILE);
            job["workflow_id"] = json!(WORKFLOW);
        }
        let source = gate_source_digest(&BTreeMap::new(), &config.jenkins_verification_profile);
        job["gate_manifest_sha256"] = json!(gate_manifest_sha256(
            &json!(config.checks),
            &json!(config.required_hosted_checks),
            Some(&source)
        ));
        let review_id = job["review_id"].as_str().unwrap();
        let repository = candidates.directory(review_id).unwrap().join("repository");
        std::fs::create_dir_all(&repository).unwrap();
        candidates
            .record(
                &job,
                &json!({
                    "review_id": job["review_id"],
                    "task_id": job["task_id"],
                    "attempt_id": job["attempt_id"],
                    "candidate_commit": job["candidate_commit"],
                    "workspace_digest": job["workspace_digest"],
                    "gate_manifest_sha256": job["gate_manifest_sha256"],
                    "gate_source_sha256": source,
                    "checks_passed": true,
                }),
            )
            .unwrap();
        let store = Arc::new(store);
        let quiesced = checks.quiesced.clone();
        let mut worker = PublicationWorker::new(
            config.clone(),
            store.clone(),
            Box::new(NoSnapshot),
            git(),
            Box::new(checks),
            GitHubPullRequestClient::new(config.clone(), Box::new(commands.clone())),
            candidates,
        );
        worker.branch_provider = provider().map(|provider| {
            Box::new(provider) as Box<dyn crate::native_jenkins::BranchProviderObject>
        });
        let branch = if branch_store.is_some() {
            PERSISTENT_BRANCH.to_string()
        } else {
            format!("forge/task-{}", job["publication_id"].as_str().unwrap())
        };
        Self {
            _scratch: scratch,
            worker,
            store,
            commands,
            quiesced,
            job,
            repository,
            branch,
        }
    }

    fn verify(&self) {
        self.commands.git(
            Some(&self.repository),
            &["rev-parse", "HEAD"],
            format!("{HEAD}\n"),
        );
        self.commands.git(
            Some(&self.repository),
            &["status", "--porcelain", "--untracked-files=all"],
            "",
        );
    }

    fn reviewed_source(&self) {
        self.verify();
        self.commands.git(
            Some(&self.repository),
            &["ls-tree", "-r", "--full-tree", "-z", HEAD],
            "",
        );
        self.verify();
    }

    fn remote(&self, head: Option<&str>) {
        let reference = format!("refs/heads/{}", self.branch);
        let response = head
            .map(|head| format!("{head}\t{reference}\n"))
            .unwrap_or_default();
        self.commands.git(
            None,
            &["ls-remote", "--heads", "--", REMOTE, &reference],
            response,
        );
    }

    fn pull_request(&self, head: &str) -> Value {
        json!({
            "number": 17,
            "html_url": PR,
            "head": {
                "ref": self.branch,
                "sha": head,
                "repo": {"full_name": REPOSITORY}
            },
            "base": {"ref": "main", "repo": {"full_name": REPOSITORY}},
        })
    }

    fn find(&self, observed: Option<&str>) {
        let rows = observed.map_or_else(|| json!([]), |head| json!([self.pull_request(head)]));
        self.list_prs("all", rows);
    }

    fn open_prs(&self, rows: Value) {
        self.list_prs("open", rows);
    }

    fn list_prs(&self, state: &str, rows: Value) {
        let branch = self.branch.replace('/', "%2F");
        self.commands.gh(
            "GET",
            &format!(
                "repos/{REPOSITORY}/pulls?state={state}&head=roachmaster%3A{branch}&base=main&per_page=100"
            ),
            None,
            Ok(serde_json::to_vec(&rows).unwrap()),
        );
    }

    fn push(&self) {
        self.verify();
        self.push_command(None);
    }

    fn push_command(&self, expected: Option<&str>) {
        let mut args = vec!["push", "--quiet"];
        let lease =
            expected.map(|head| format!("--force-with-lease=refs/heads/{}:{head}", self.branch));
        if let Some(lease) = lease.as_deref() {
            args.push(lease);
        }
        let update = format!("{HEAD}:refs/heads/{}", self.branch);
        args.extend(["--", REMOTE, &update]);
        self.commands.git(Some(&self.repository), &args, "");
    }

    fn post(&self, response: PublicationResult<Vec<u8>>) {
        self.commands.gh(
            "POST",
            &format!("repos/{REPOSITORY}/pulls"),
            Some(json!({
                "head": self.branch,
                "base": "main",
                "draft": true,
                "maintainer_can_modify": false,
            })),
            response,
        );
    }

    fn run(&mut self) {
        *self.store.pending.lock().unwrap() = Some(self.job.clone());
        assert!(self.worker.run_once().unwrap());
        let claim = if self.store.persistent {
            "persistent:worker-1-publisher"
        } else {
            "worker-1-publisher"
        };
        assert_eq!(&*self.store.claims.lock().unwrap(), &[claim]);
        self.commands.complete();
    }

    fn assert_receipt(&self, index: usize, status: &str, url: Option<&str>) {
        let receipts = self.store.receipts.lock().unwrap();
        let receipt = &receipts[index];
        assert_eq!(receipt.status, status);
        assert_eq!(receipt.branch.as_deref(), Some(self.branch.as_str()));
        assert_eq!(receipt.head.as_deref(), Some(HEAD));
        assert_eq!(receipt.url.as_deref(), url);
    }
}

#[test]
fn worker_creates_a_verified_draft_then_finishes_the_claim() {
    let mut fixture = WorkerFixture::new();
    fixture.reviewed_source();
    fixture.remote(None);
    fixture.find(None);
    fixture.push();
    fixture.remote(Some(HEAD));
    fixture.post(Ok(serde_json::to_vec(&fixture.pull_request(HEAD)).unwrap()));
    fixture.run();

    assert_eq!(
        &*fixture.quiesced.lock().unwrap(),
        std::slice::from_ref(&fixture.job)
    );
    fixture.assert_receipt(0, "publishing", None);
    fixture.assert_receipt(1, "published", Some(PR));
    assert_eq!(fixture.store.receipts.lock().unwrap().len(), 2);
    assert!(!fixture.worker.run_once().unwrap());
    fixture.worker.stop.store(true, Ordering::SeqCst);
    assert!(!fixture.worker.run_once().unwrap());
    assert_eq!(fixture.store.claims.lock().unwrap().len(), 2);
}

#[test]
fn worker_reconciles_an_uncertain_pr_ack_only_against_the_same_remote_head() {
    for (remote_after_ack, expected, url) in
        [(HEAD, "published", Some(PR)), (OTHER, "failed", None)]
    {
        let mut fixture = WorkerFixture::new();
        fixture.reviewed_source();
        fixture.remote(None);
        fixture.find(None);
        fixture.push();
        fixture.remote(Some(HEAD));
        fixture.post(Err(PublicationError::new("pull_request_ack_uncertain")));
        fixture.find(Some(HEAD));
        fixture.remote(Some(remote_after_ack));
        fixture.run();

        fixture.assert_receipt(0, "publishing", None);
        fixture.assert_receipt(1, expected, url);
        let receipts = fixture.store.receipts.lock().unwrap();
        assert_eq!(receipts.len(), 2);
        let summary = if url.is_some() {
            "uncertain acknowledgement"
        } else {
            "pull_request_ack_uncertain"
        };
        assert!(receipts[1].summary.contains(summary));
    }
}

#[test]
fn worker_fast_forwards_the_previous_candidate_and_keeps_the_existing_pr() {
    let mut fixture = WorkerFixture::new();
    fixture.job["expected_remote_head"] = json!(PREVIOUS);
    fixture.reviewed_source();
    fixture.remote(Some(PREVIOUS));
    fixture.find(Some(PREVIOUS));
    fixture.commands.git(
        Some(&fixture.repository),
        &["merge-base", "--is-ancestor", PREVIOUS, HEAD],
        "",
    );
    fixture.push();
    fixture.remote(Some(HEAD));
    fixture.find(Some(HEAD));
    fixture.run();

    fixture.assert_receipt(1, "published", Some(PR));
    assert_eq!(fixture.store.receipts.lock().unwrap().len(), 2);
}

#[test]
fn worker_stops_when_source_authorization_or_verification_scope_changes() {
    for (changed_candidate, reason) in [
        (true, "review_authorization_changed"),
        (false, "verification_scope_active"),
    ] {
        let checks = ReviewedOnly {
            denied: !changed_candidate,
            ..ReviewedOnly::default()
        };
        let mut fixture = WorkerFixture::configured(ClaimStore::default(), checks);
        if changed_candidate {
            fixture.job["candidate_commit"] = json!(OTHER);
        }
        fixture.run();

        let receipts = fixture.store.receipts.lock().unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].status, "failed");
        assert!(receipts[0].summary.contains(reason));
        assert_eq!(receipts[0].branch, None);
        assert_eq!(receipts[0].head, None);
        assert_eq!(receipts[0].url, None);
    }
}

#[test]
fn worker_stops_after_losing_its_publishing_lease() {
    let store = ClaimStore {
        lose_after_publishing: true,
        ..ClaimStore::default()
    };
    let mut fixture = WorkerFixture::configured(store, ReviewedOnly::default());
    fixture.reviewed_source();
    fixture.run();

    fixture.assert_receipt(0, "publishing", None);
    assert_eq!(fixture.store.receipts.lock().unwrap().len(), 1);
    assert_eq!(
        &*fixture.store.rejected_finishes.lock().unwrap(),
        &["failed"]
    );
}

#[test]
fn worker_rejects_a_held_publication_lock_without_quiescing_or_touching_remote() {
    let mut fixture = WorkerFixture::new();
    let lock = fixture.worker.config.state_root().join(format!(
        "{}.lock",
        fixture.job["publication_id"].as_str().unwrap()
    ));
    let file = std::fs::File::create(lock).unwrap();
    file.lock().unwrap();
    fixture.run();

    assert!(fixture.quiesced.lock().unwrap().is_empty());
    let receipts = fixture.store.receipts.lock().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].status, "failed");
    assert!(receipts[0].summary.contains("publication_already_owned"));
    file.unlock().unwrap();
}

const PROFILE: &str = "codex-primary";
const PERSISTENT_BRANCH: &str = "feature/codex";
const WORKFLOW: &str = "123e4567-e89b-42d3-a456-426614174006";
const DIFFERENT_WORKFLOW: &str = "123e4567-e89b-42d3-a456-426614174007";
const EPOCH: i64 = 27;

#[derive(Default)]
struct BranchState {
    workflow: Option<String>,
    head: Option<String>,
    active_pr: Option<String>,
    ownership_checks: usize,
    records: Vec<(String, Option<String>)>,
}

#[derive(Clone, Default)]
struct BranchStore(Arc<Mutex<BranchState>>);

impl BranchStore {
    fn seeded(state: BranchState) -> Self {
        Self(Arc::new(Mutex::new(state)))
    }
}

impl BranchProviderPort for BranchStore {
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
        assert_eq!((project_alias, agent_profile), ("homelab", PROFILE));
        assert_eq!(branch_name, PERSISTENT_BRANCH);
        assert_eq!(
            branch_scope,
            branch_scope_for_branch(PERSISTENT_BRANCH).unwrap()
        );
        assert_eq!((scope_kind, scope_id), ("native_workflow", WORKFLOW));
        let job = super::job();
        assert_eq!(Some(root_task_id), job["task_id"].as_str());
        assert_eq!(Some(task_id), job["task_id"].as_str());
        assert_eq!(review_id, job["review_id"].as_str());
        assert_eq!(publication_id, job["publication_id"].as_str());

        let mut state = self.0.lock().unwrap();
        let reentrant = match state.workflow.as_deref() {
            Some(owner) if owner != scope_id => {
                return Ok(json!({
                    "acquired": false,
                    "active_scope_kind": scope_kind,
                    "active_scope_id": owner,
                    "reservation_epoch": EPOCH,
                }));
            }
            owner => owner.is_some(),
        };
        state.workflow = Some(scope_id.to_string());
        Ok(json!({
            "acquired": true,
            "branch_name": branch_name,
            "branch_scope": branch_scope,
            "reservation_epoch": EPOCH,
            "head_commit_sha": state.head,
            "active_candidate_commit": state.head,
            "active_pr_url": state.active_pr,
            "reentrant": reentrant,
        }))
    }

    fn agent_branch_verify_owner(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
    ) -> Result<Value, BranchError> {
        assert_eq!(
            (project_alias, agent_profile, scope_kind),
            ("homelab", PROFILE, "native_workflow")
        );
        assert_eq!(scope_id, WORKFLOW);
        let mut state = self.0.lock().unwrap();
        state.ownership_checks += 1;
        Ok(json!({"valid": state.workflow.as_deref() == Some(scope_id) && expected_epoch == EPOCH}))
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
        project_alias: &str,
        agent_profile: &str,
        scope_kind: &str,
        scope_id: &str,
        expected_epoch: i64,
        candidate_commit: Option<&str>,
        pr_url: Option<&str>,
        publication_id: Option<&str>,
    ) -> Result<Value, BranchError> {
        assert_eq!(
            (project_alias, agent_profile, scope_kind),
            ("homelab", PROFILE, "native_workflow")
        );
        assert_eq!(scope_id, WORKFLOW);
        assert_eq!(publication_id, super::job()["publication_id"].as_str());
        let mut state = self.0.lock().unwrap();
        if state.workflow.as_deref() != Some(scope_id) || expected_epoch != EPOCH {
            return Err(BranchError::Store("lost branch reservation".to_string()));
        }
        let head = candidate_commit.expect("publication records its reviewed candidate");
        state.head = Some(head.to_string());
        if let Some(url) = pr_url {
            state.active_pr = Some(url.to_string());
        }
        state
            .records
            .push((head.to_string(), pr_url.map(str::to_string)));
        Ok(json!({"active_candidate_commit": state.head, "active_pr_url": state.active_pr}))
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
        panic!("publication must leave the reservation active for independent merge")
    }
}

#[test]
fn persistent_worker_reserves_and_confirms_the_candidate_before_creating_a_draft() {
    for matching_open_pr in [false, true] {
        let branch_store = BranchStore::default();
        let mut fixture = WorkerFixture::persistent(branch_store.clone());
        fixture.reviewed_source();
        fixture.remote(None);
        fixture.open_prs(json!([]));
        fixture.verify();
        fixture.open_prs(json!([]));
        fixture.push_command(Some(""));
        fixture.remote(Some(HEAD));
        if matching_open_pr {
            fixture.open_prs(json!([fixture.pull_request(HEAD)]));
        } else {
            fixture.open_prs(json!([]));
            fixture.post(Ok(serde_json::to_vec(&fixture.pull_request(HEAD)).unwrap()));
        }
        fixture.run();

        fixture.assert_receipt(0, "publishing", None);
        fixture.assert_receipt(1, "published", Some(PR));
        let state = branch_store.0.lock().unwrap();
        assert_eq!(state.workflow.as_deref(), Some(WORKFLOW));
        assert_eq!(state.head.as_deref(), Some(HEAD));
        assert_eq!(state.active_pr.as_deref(), Some(PR));
        assert_eq!(state.ownership_checks, 1);
        assert_eq!(
            state.records,
            [
                (HEAD.to_string(), None),
                (HEAD.to_string(), Some(PR.to_string())),
            ]
        );
    }
}

#[test]
fn persistent_worker_updates_the_reserved_pr_at_its_confirmed_old_head() {
    let branch_store = BranchStore::seeded(BranchState {
        workflow: Some(WORKFLOW.to_string()),
        head: Some(PREVIOUS.to_string()),
        active_pr: Some(PR.to_string()),
        ..BranchState::default()
    });
    let mut fixture = WorkerFixture::persistent(branch_store.clone());
    fixture.reviewed_source();
    fixture.remote(Some(PREVIOUS));
    fixture.open_prs(json!([fixture.pull_request(PREVIOUS)]));
    fixture.verify();
    fixture.open_prs(json!([fixture.pull_request(PREVIOUS)]));
    fixture.push_command(Some(PREVIOUS));
    fixture.remote(Some(HEAD));
    fixture.open_prs(json!([fixture.pull_request(HEAD)]));
    fixture.run();

    fixture.assert_receipt(1, "published", Some(PR));
    let state = branch_store.0.lock().unwrap();
    assert_eq!(state.ownership_checks, 1);
    assert_eq!(
        state.records,
        [
            (HEAD.to_string(), None),
            (HEAD.to_string(), Some(PR.to_string())),
        ]
    );
}

#[test]
fn persistent_worker_stops_before_remote_writes_for_changed_open_pr_or_head() {
    for unexpected_remote_head in [false, true] {
        let branch_store = BranchStore::default();
        let mut fixture = WorkerFixture::persistent(branch_store.clone());
        let reason = if unexpected_remote_head {
            fixture.reviewed_source();
            fixture.remote(Some(OTHER));
            "remote_branch_identity_changed"
        } else {
            fixture.reviewed_source();
            fixture.remote(None);
            fixture.open_prs(json!([]));
            fixture.verify();
            fixture.open_prs(json!([fixture.pull_request(OTHER)]));
            "branch_open_pr_conflict"
        };
        fixture.open_prs(json!([]));
        fixture.run();

        fixture.assert_receipt(0, "publishing", None);
        fixture.assert_receipt(1, "failed", None);
        assert!(fixture.store.receipts.lock().unwrap()[1]
            .summary
            .contains(reason));
        let state = branch_store.0.lock().unwrap();
        assert!(state.records.is_empty());
        assert!(state.head.is_none());
        assert!(state.active_pr.is_none());
        assert_eq!(state.ownership_checks, usize::from(!unexpected_remote_head));
    }
}

#[test]
fn persistent_worker_does_not_reconcile_a_conflicting_workflow_reservation() {
    let branch_store = BranchStore::seeded(BranchState {
        workflow: Some(DIFFERENT_WORKFLOW.to_string()),
        ..BranchState::default()
    });
    let mut fixture = WorkerFixture::persistent(branch_store.clone());
    fixture.reviewed_source();
    fixture.run();

    let receipts = fixture.store.receipts.lock().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].status, "failed");
    assert!(receipts[0].summary.contains("branch_ownership_conflict"));
    assert!(receipts[0].branch.is_none());
    assert_eq!(receipts[0].head.as_deref(), Some(HEAD));
    assert!(receipts[0].url.is_none());
    let state = branch_store.0.lock().unwrap();
    assert_eq!(state.workflow.as_deref(), Some(DIFFERENT_WORKFLOW));
    assert!(state.records.is_empty());
    assert_eq!(state.ownership_checks, 0);
}
