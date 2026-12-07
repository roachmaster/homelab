use super::super::{config, job};
use super::{BranchStore, ClaimStore, Commands, NoSnapshot, ReviewedOnly};
use crate::publication::publication::PublicationWorker;
use crate::publication::publication_clients::{
    GitHubPullRequestClient, GitRepositoryProvider, PublicationResult,
};
use crate::worker::agent_branch::{
    AgentBranchProvider, EPHEMERAL_BRANCH_POLICY, PERSISTENT_BRANCH_POLICY,
};
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_job::{gate_manifest_sha256, gate_source_digest};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub(super) const REPOSITORY: &str = "roachmaster/homelab";
pub(super) const REMOTE: &str = "https://github.com/roachmaster/homelab.git";
pub(super) const PR: &str = "https://github.com/roachmaster/homelab/pull/17";
pub(super) const HEAD: &str = "cccccccccccccccccccccccccccccccccccccccc";
pub(super) const PREVIOUS: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(super) const OTHER: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";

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

pub(super) struct WorkerFixture {
    _scratch: Scratch,
    pub(super) worker: PublicationWorker,
    pub(super) store: Arc<ClaimStore>,
    pub(super) commands: Commands,
    pub(super) quiesced: Arc<Mutex<Vec<Value>>>,
    pub(super) job: Value,
    pub(super) repository: PathBuf,
    pub(super) branch: String,
}

impl WorkerFixture {
    pub(super) fn new() -> Self {
        Self::configured(ClaimStore::default(), ReviewedOnly::default())
    }

    pub(super) fn configured(store: ClaimStore, checks: ReviewedOnly) -> Self {
        Self::configured_for_branch(store, checks, None)
    }

    pub(super) fn persistent(branch_store: BranchStore) -> Self {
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
                    Box::new(provider)
                        as Box<dyn crate::publication::publication_clients::PublicationBranchPort>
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
            Box::new(provider) as Box<dyn crate::publication::native_jenkins::BranchProviderObject>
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

    pub(super) fn verify(&self) {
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

    pub(super) fn reviewed_source(&self) {
        self.verify();
        self.commands.git(
            Some(&self.repository),
            &["ls-tree", "-r", "--full-tree", "-z", HEAD],
            "",
        );
        self.verify();
    }

    pub(super) fn remote(&self, head: Option<&str>) {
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

    pub(super) fn pull_request(&self, head: &str) -> Value {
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

    pub(super) fn find(&self, observed: Option<&str>) {
        let rows = observed.map_or_else(|| json!([]), |head| json!([self.pull_request(head)]));
        self.list_prs("all", rows);
    }

    pub(super) fn open_prs(&self, rows: Value) {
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

    pub(super) fn push(&self) {
        self.verify();
        self.push_command(None);
    }

    pub(super) fn push_command(&self, expected: Option<&str>) {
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

    pub(super) fn post(&self, response: PublicationResult<Vec<u8>>) {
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

    pub(super) fn run(&mut self) {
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

    pub(super) fn assert_receipt(&self, index: usize, status: &str, url: Option<&str>) {
        let receipts = self.store.receipts.lock().unwrap();
        let receipt = &receipts[index];
        assert_eq!(receipt.status, status);
        assert_eq!(receipt.branch.as_deref(), Some(self.branch.as_str()));
        assert_eq!(receipt.head.as_deref(), Some(HEAD));
        assert_eq!(receipt.url.as_deref(), url);
    }
}

pub(super) const PROFILE: &str = "codex-primary";
pub(super) const PERSISTENT_BRANCH: &str = "feature/codex";
pub(super) const WORKFLOW: &str = "123e4567-e89b-42d3-a456-426614174006";
pub(super) const DIFFERENT_WORKFLOW: &str = "123e4567-e89b-42d3-a456-426614174007";
pub(super) const EPOCH: i64 = 27;
