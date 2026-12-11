//! Offline bare-remote proof for `FORGE_JOB_ACTION=publish` and per-agent ref scoping.

use crate::worker::workspace_sync::{
    canonical_agent_feature_ref, Assignment, CheckoutError, CheckoutReceipt, PublishGrant,
    SyncAttempt, SyncScope, WorkspaceCheckout, WorkspaceJobOrder, WorkspaceWriterTask,
    WriterMessage,
};
use forge_clients::{
    fs::{FsConfig, FsService, SystemFsClient},
    git::{GitClient, GitError, GitOps, GitPolicy},
    process::{
        boot::Config as ProcessConfig, EnvPolicy, ProcessRequest, StdinPolicy, StdioPolicy,
        SystemProcessClient, TeardownPolicy, TimeoutPolicy,
    },
};
use forge_core::{io_client::IoClient, task::Task};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn real_git() -> GitClient<SystemProcessClient> {
    GitClient::new(
        SystemProcessClient::new(ProcessConfig::default()),
        GitPolicy::default(),
    )
}

fn real_fs() -> FsService {
    FsService::from_io(SystemFsClient::new(FsConfig::default()))
}

fn git_text(git: &GitClient<SystemProcessClient>, repo: &Path, args: &[&str]) -> String {
    let out = git.run_bytes(repo, args).expect("git command succeeded");
    String::from_utf8(out).expect("utf8").trim().to_owned()
}

/// Build a real local bare remote with `refs/heads/main`, `refs/heads/feature/agy`,
/// and `refs/heads/feature/codex`, plus an `agy` checkout containing a new unpushed commit.
struct BareRemoteFixture {
    _root: TempDir,
    remote: PathBuf,
    checkout: PathBuf,
    evidence: PathBuf,
    main_oid: String,
    initial_agy_oid: String,
    initial_codex_oid: String,
    git: GitClient<SystemProcessClient>,
    fs: FsService,
}

impl BareRemoteFixture {
    fn setup() -> Self {
        let root = TempDir::new("forge-slice3-bare-publish");
        let remote = root.path().join("remote.git");
        let seed = root.path().join("seed");
        let checkout = root.path().join("workspace");
        let evidence = root.path().join("evidence");
        std::fs::create_dir_all(&remote).unwrap();
        std::fs::create_dir_all(&seed).unwrap();
        std::fs::create_dir_all(&evidence).unwrap();

        let git = real_git();
        let fs = real_fs();

        git.run_bytes(&remote, &["init", "--bare", "--initial-branch=main"])
            .unwrap();
        git.run_bytes(&seed, &["init", "--initial-branch=main"])
            .unwrap();
        git.run_bytes(&seed, &["config", "user.name", "Fixture"])
            .unwrap();
        git.run_bytes(&seed, &["config", "user.email", "fixture@forge.invalid"])
            .unwrap();
        std::fs::write(seed.join("README.md"), "base\n").unwrap();
        git.run_bytes(&seed, &["add", "README.md"]).unwrap();
        git.run_bytes(&seed, &["commit", "-m", "initial main"])
            .unwrap();
        let main_oid = git_text(&git, &seed, &["rev-parse", "HEAD"]);
        git.run_bytes(
            &seed,
            &["push", remote.to_str().unwrap(), "HEAD:refs/heads/main"],
        )
        .unwrap();
        git.run_bytes(
            &seed,
            &[
                "push",
                remote.to_str().unwrap(),
                "HEAD:refs/heads/feature/agy",
            ],
        )
        .unwrap();
        git.run_bytes(
            &seed,
            &[
                "push",
                remote.to_str().unwrap(),
                "HEAD:refs/heads/feature/codex",
            ],
        )
        .unwrap();

        let initial_agy_oid = git_text(&git, &remote, &["rev-parse", "refs/heads/feature/agy"]);
        let initial_codex_oid = git_text(&git, &remote, &["rev-parse", "refs/heads/feature/codex"]);

        // Clone `feature/agy` into the agent's checkout and make a new local agent commit.
        std::fs::create_dir_all(&checkout).unwrap();
        git.run_bytes(
            &checkout,
            &[
                "clone",
                "--no-local",
                "--no-tags",
                "--single-branch",
                "--branch",
                "feature/agy",
                "--",
                remote.to_str().unwrap(),
                ".",
            ],
        )
        .unwrap();
        std::fs::write(checkout.join("slice3.txt"), "agent turn work\n").unwrap();

        Self {
            _root: root,
            remote,
            checkout,
            evidence,
            main_oid,
            initial_agy_oid,
            initial_codex_oid,
            git,
            fs,
        }
    }

    fn agy_assignment() -> Assignment {
        Assignment {
            scope: SyncScope {
                owner: "mission-control".into(),
                project: "homelab".into(),
                agent: "agy".into(),
            },
            namespace: "cicd".into(),
            claim: "forge-agy-proxy-smoke-workspace".into(),
            branch: "feature/agy".into(),
        }
    }

    fn remote_ref(&self, reference: &str) -> String {
        git_text(&self.git, &self.remote, &["rev-parse", reference])
    }
}

struct CountingGitSpy {
    policy: GitPolicy,
    calls: AtomicUsize,
}

impl CountingGitSpy {
    fn new() -> Self {
        Self {
            policy: GitPolicy::default(),
            calls: AtomicUsize::new(0),
        }
    }

    fn count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl GitOps for CountingGitSpy {
    fn policy(&self) -> &GitPolicy {
        &self.policy
    }
    fn build_request(
        &self,
        _repo: &Path,
        args: &[&str],
        _timeout_override: Option<Duration>,
    ) -> ProcessRequest {
        ProcessRequest {
            argv: args.iter().map(|s| (*s).to_string()).collect(),
            cwd: None,
            env: EnvPolicy::Inherit,
            stdin: StdinPolicy::Null,
            stdio: StdioPolicy::Capture {
                max_stdout: None,
                max_stderr: None,
                discard_stderr: false,
            },
            timeout: TimeoutPolicy::Bounded(Duration::from_secs(5)),
            teardown: TeardownPolicy::KillChild,
            credentials: None,
        }
    }
    fn run_bytes(&self, _repo: &Path, _args: &[&str]) -> Result<Vec<u8>, GitError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }
    fn workspace_bundle(&self, _repo: &Path, _branch: &str) -> Result<Vec<u8>, GitError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(Vec::new())
    }
    fn run_bytes_with_timeout(
        &self,
        repo: &Path,
        args: &[&str],
        _timeout: Duration,
    ) -> Result<Vec<u8>, GitError> {
        self.run_bytes(repo, args)
    }
}

struct DenyGate;

impl IoClient for DenyGate {
    type Request = CheckoutReceipt;
    type Response = ();
    type Error = String;

    fn execute(&self, _request: CheckoutReceipt) -> Result<(), String> {
        Err("verification receipt missing or rejected".into())
    }
}

#[test]
fn bare_remote_writer_publish_enforces_receipt_gate_and_pushes_agent_branch() {
    let fixture = BareRemoteFixture::setup();
    let assignment = BareRemoteFixture::agy_assignment();

    // Step 1: prepare the checkout under lease L1 to obtain a verified CheckoutReceipt.
    let prepare_lease = Uuid::new_v4();
    let prepare_job = Uuid::new_v4();
    let prepare_pod = Uuid::new_v4();
    let prepare_json = json!({
        "generation": 1,
        "job_uid": prepare_job,
        "pod_uid": prepare_pod,
        "assignment": assignment,
        "lease": prepare_lease,
        "kind": "Sync",
        "main": fixture.main_oid,
    });
    let prepare_order = WorkspaceJobOrder::read(
        serde_json::to_vec(&prepare_json).unwrap().as_slice(),
        "workspace-job",
        "agy",
        &prepare_lease.to_string(),
        &prepare_job.to_string(),
        &prepare_pod.to_string(),
    )
    .unwrap();
    let prepared = WorkspaceWriterTask {
        git: &fixture.git,
        fs: &fixture.fs,
        checkout: &fixture.checkout,
        evidence: &fixture.evidence,
        remote: fixture.remote.to_str().unwrap(),
        action: "prepare",
    }
    .run(prepare_order)
    .unwrap();
    let WriterMessage::Prepared { checkout: receipt } = prepared else {
        panic!("expected Prepared outcome, got {prepared:?}");
    };
    assert_ne!(receipt.candidate, fixture.initial_agy_oid);
    assert_eq!(
        fixture.remote_ref("refs/heads/feature/agy"),
        fixture.initial_agy_oid,
        "prepare alone must never push to the bare remote"
    );

    // Step 2: publish order WITHOUT a receipt grant is refused before touching the remote.
    let no_receipt_lease = Uuid::new_v4();
    let no_receipt_job = Uuid::new_v4();
    let no_receipt_pod = Uuid::new_v4();
    let no_receipt_json = json!({
        "stopped_predecessor": {
            "generation": 1,
            "lease": prepare_lease,
            "job_uid": prepare_job,
            "pod_uid": prepare_pod,
        },
        "generation": 2,
        "job_uid": no_receipt_job,
        "pod_uid": no_receipt_pod,
        "assignment": assignment,
        "lease": no_receipt_lease,
        "kind": "Publish",
        "main": fixture.main_oid,
    });
    let no_receipt_order = WorkspaceJobOrder::read(
        serde_json::to_vec(&no_receipt_json).unwrap().as_slice(),
        "workspace-job",
        "agy",
        &no_receipt_lease.to_string(),
        &no_receipt_job.to_string(),
        &no_receipt_pod.to_string(),
    )
    .unwrap();
    let err = WorkspaceWriterTask {
        git: &fixture.git,
        fs: &fixture.fs,
        checkout: &fixture.checkout,
        evidence: &fixture.evidence,
        remote: fixture.remote.to_str().unwrap(),
        action: "publish",
    }
    .run(no_receipt_order)
    .unwrap_err();
    assert!(err.contains("operation differs"), "unexpected error: {err}");
    assert_eq!(
        fixture.remote_ref("refs/heads/feature/agy"),
        fixture.initial_agy_oid,
        "no receipt must mean no push"
    );

    // Step 3: publish with an explicit rejecting receipt gate also refuses the push.
    let digest = "a".repeat(64);
    let publish_grant = PublishGrant {
        receipt: receipt.clone(),
        target_ref: "refs/heads/feature/agy".into(),
        verification_digest: digest.clone(),
    };
    let denied_lease = Uuid::new_v4();
    let denied_job = Uuid::new_v4();
    let denied_pod = Uuid::new_v4();
    let denied_json = json!({
        "stopped_predecessor": {
            "generation": 1,
            "lease": prepare_lease,
            "job_uid": prepare_job,
            "pod_uid": prepare_pod,
        },
        "generation": 2,
        "job_uid": denied_job,
        "pod_uid": denied_pod,
        "assignment": assignment,
        "lease": denied_lease,
        "kind": "Publish",
        "main": fixture.main_oid,
        "publish": publish_grant,
    });
    let denied_order = WorkspaceJobOrder::read(
        serde_json::to_vec(&denied_json).unwrap().as_slice(),
        "workspace-job",
        "agy",
        &denied_lease.to_string(),
        &denied_job.to_string(),
        &denied_pod.to_string(),
    )
    .unwrap();
    let denied_outcome = WorkspaceWriterTask {
        git: &fixture.git,
        fs: &fixture.fs,
        checkout: &fixture.checkout,
        evidence: &fixture.evidence,
        remote: fixture.remote.to_str().unwrap(),
        action: "publish",
    }
    .run_with_publish_gate(denied_order, &DenyGate)
    .unwrap();
    assert!(
        matches!(denied_outcome, WriterMessage::Retry { .. }),
        "rejected gate must not publish: {denied_outcome:?}"
    );
    assert_eq!(
        fixture.remote_ref("refs/heads/feature/agy"),
        fixture.initial_agy_oid,
        "rejected receipt gate must leave remote unchanged"
    );

    // Step 4: FORGE_JOB_ACTION=publish with a valid verified receipt pushes to refs/heads/feature/agy.
    let publish_lease = Uuid::new_v4();
    let publish_job = Uuid::new_v4();
    let publish_pod = Uuid::new_v4();
    let publish_json = json!({
        "stopped_predecessor": {
            "generation": 2,
            "lease": denied_lease,
            "job_uid": denied_job,
            "pod_uid": denied_pod,
        },
        "generation": 3,
        "job_uid": publish_job,
        "pod_uid": publish_pod,
        "assignment": assignment,
        "lease": publish_lease,
        "kind": "Publish",
        "main": fixture.main_oid,
        "publish": publish_grant,
    });
    let publish_order = WorkspaceJobOrder::read(
        serde_json::to_vec(&publish_json).unwrap().as_slice(),
        "workspace-job",
        "agy",
        &publish_lease.to_string(),
        &publish_job.to_string(),
        &publish_pod.to_string(),
    )
    .unwrap();
    let published = WorkspaceWriterTask {
        git: &fixture.git,
        fs: &fixture.fs,
        checkout: &fixture.checkout,
        evidence: &fixture.evidence,
        remote: fixture.remote.to_str().unwrap(),
        action: "publish",
    }
    .run(publish_order)
    .unwrap();
    assert_eq!(
        published,
        WriterMessage::Published {
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: fixture.initial_agy_oid.clone(),
            after_oid: receipt.candidate.clone(),
            tree_sha: receipt.candidate_tree.clone(),
            verification_digest: digest,
        }
    );
    assert_eq!(
        fixture.remote_ref("refs/heads/feature/agy"),
        receipt.candidate,
        "bare remote refs/heads/feature/agy must advance to the verified candidate commit"
    );
    assert_eq!(
        fixture.remote_ref("refs/heads/feature/codex"),
        fixture.initial_codex_oid,
        "other agents' branches must remain untouched"
    );
    assert_eq!(
        fixture.remote_ref("refs/heads/main"),
        fixture.main_oid,
        "main must remain untouched"
    );
}

#[test]
fn cross_agent_and_upper_branch_publish_attempts_fail_locally_before_any_network_call() {
    let assignment = BareRemoteFixture::agy_assignment();
    let spy = CountingGitSpy::new();
    let fs = real_fs();
    let checkout = WorkspaceCheckout::new(
        &spy,
        &fs,
        PathBuf::from("/tmp/forge-cross-agent-never-touched"),
        "https://github.com/roachmaster/homelab.git".into(),
        assignment.clone(),
    )
    .unwrap();
    let receipt = CheckoutReceipt {
        attempt: SyncAttempt {
            scope: assignment.scope.clone(),
            lease: Uuid::new_v4(),
            main_revision: "1".repeat(40),
        },
        assigned_branch: "feature/agy".into(),
        fetched_feature: "2".repeat(40),
        checkpoint: "3".repeat(40),
        candidate: "4".repeat(40),
        candidate_tree: "5".repeat(40),
        bundle: None,
    };

    for forbidden in [
        "refs/heads/feature/codex",
        "refs/heads/feature/grok",
        "refs/heads/feature/muse",
        "refs/heads/main",
        "refs/heads/rc",
        "refs/heads/release",
        "refs/tags/v1",
    ] {
        let err = checkout
            .publish_verified_ref(&receipt, forbidden, &DenyGate)
            .unwrap_err();
        assert_eq!(
            err,
            CheckoutError::CrossAgentRefRefused {
                agent: "agy".into(),
                attempted_ref: forbidden.into(),
                allowed_ref: "refs/heads/feature/agy".into(),
            }
        );
        assert_eq!(
            spy.count(),
            0,
            "zero Git subprocess or network calls permitted on forbidden ref {forbidden}"
        );

        // Also rejected at WorkspaceJobOrder::read admission boundary before any task runs.
        let lease = Uuid::new_v4();
        let job = Uuid::new_v4();
        let pod = Uuid::new_v4();
        let order = json!({
            "generation": 1,
            "job_uid": job,
            "pod_uid": pod,
            "assignment": assignment,
            "lease": lease,
            "kind": "Publish",
            "main": "1".repeat(40),
            "publish": {
                "receipt": receipt,
                "target_ref": forbidden,
                "verification_digest": "b".repeat(64),
            }
        });
        let read_err = WorkspaceJobOrder::read(
            serde_json::to_vec(&order).unwrap().as_slice(),
            "workspace-job",
            "agy",
            &lease.to_string(),
            &job.to_string(),
            &pod.to_string(),
        )
        .err()
        .expect("cross-agent target_ref must be rejected at admission");
        assert!(
            read_err.contains("refused cross-agent or non-feature publish target"),
            "unexpected admission error: {read_err}"
        );
    }

    assert_eq!(
        canonical_agent_feature_ref("agy").unwrap(),
        "refs/heads/feature/agy"
    );
    assert!(canonical_agent_feature_ref("unknown").is_err());
}
