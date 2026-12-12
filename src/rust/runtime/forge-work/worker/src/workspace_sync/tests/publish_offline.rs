//! Offline bare-remote proof for `FORGE_JOB_ACTION=publish`, independent
//! publication receipt authority verification, and per-agent ref scoping.

use crate::worker::workspace_sync::{
    canonical_agent_feature_ref, Assignment, CheckoutError, CheckoutReceipt,
    FilePublishReceiptAuthority, PublishAuthorityQuery, PublishGrant, SyncAttempt, SyncScope,
    VerifiedPublishReceipt, WorkspaceCheckout, WorkspaceJobOrder, WorkspaceWriterTask,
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
    receipt_dir: PathBuf,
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
        let receipt_dir = root.path().join("authority");
        for dir in [&remote, &seed, &evidence, &receipt_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }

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
            receipt_dir,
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

struct DenyCheckoutGate;

impl IoClient for DenyCheckoutGate {
    type Request = CheckoutReceipt;
    type Response = ();
    type Error = String;

    fn execute(&self, _request: CheckoutReceipt) -> Result<(), String> {
        Err("verification receipt missing or rejected".into())
    }
}

struct EmptyAuthority;

impl IoClient for EmptyAuthority {
    type Request = PublishAuthorityQuery;
    type Response = Option<VerifiedPublishReceipt>;
    type Error = String;

    fn execute(
        &self,
        _request: PublishAuthorityQuery,
    ) -> Result<Option<VerifiedPublishReceipt>, String> {
        Ok(None)
    }
}

#[test]
fn bare_remote_writer_publish_enforces_independent_authority_and_pushes_agent_branch() {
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

    // Step 2: an order attempting to self-supply its own `receipt` field is rejected at parse time.
    let self_supplied_lease = Uuid::new_v4();
    let self_supplied_job = Uuid::new_v4();
    let self_supplied_pod = Uuid::new_v4();
    let receipt_id = Uuid::new_v4();
    let digest = "a".repeat(64);
    let self_supplied_json = json!({
        "stopped_predecessor": {
            "generation": 1,
            "lease": prepare_lease,
            "job_uid": prepare_job,
            "pod_uid": prepare_pod,
        },
        "generation": 2,
        "job_uid": self_supplied_job,
        "pod_uid": self_supplied_pod,
        "assignment": assignment,
        "lease": self_supplied_lease,
        "kind": "Publish",
        "main": fixture.main_oid,
        "publish": {
            "receipt_id": receipt_id,
            "receipt": receipt,
            "target_ref": "refs/heads/feature/agy",
            "verification_digest": digest,
        },
    });
    assert!(
        WorkspaceJobOrder::read(
            serde_json::to_vec(&self_supplied_json).unwrap().as_slice(),
            "workspace-job",
            "agy",
            &self_supplied_lease.to_string(),
            &self_supplied_job.to_string(),
            &self_supplied_pod.to_string(),
        )
        .is_err(),
        "order payload must never be allowed to self-supply a CheckoutReceipt"
    );

    // Step 3: publish order WITHOUT an independent authority fails closed via Task::run.
    let publish_grant = PublishGrant {
        receipt_id,
        target_ref: "refs/heads/feature/agy".into(),
        verification_digest: digest.clone(),
    };
    let no_auth_lease = Uuid::new_v4();
    let no_auth_job = Uuid::new_v4();
    let no_auth_pod = Uuid::new_v4();
    let no_auth_json = json!({
        "stopped_predecessor": {
            "generation": 1,
            "lease": prepare_lease,
            "job_uid": prepare_job,
            "pod_uid": prepare_pod,
        },
        "generation": 2,
        "job_uid": no_auth_job,
        "pod_uid": no_auth_pod,
        "assignment": assignment,
        "lease": no_auth_lease,
        "kind": "Publish",
        "main": fixture.main_oid,
        "publish": publish_grant,
    });
    let no_auth_order = WorkspaceJobOrder::read(
        serde_json::to_vec(&no_auth_json).unwrap().as_slice(),
        "workspace-job",
        "agy",
        &no_auth_lease.to_string(),
        &no_auth_job.to_string(),
        &no_auth_pod.to_string(),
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
    .run(no_auth_order)
    .unwrap_err();
    assert!(
        err.contains("independent verified receipt authority"),
        "unexpected error: {err}"
    );
    assert_eq!(
        fixture.remote_ref("refs/heads/feature/agy"),
        fixture.initial_agy_oid,
        "missing authority must leave remote untouched"
    );

    // Step 4: publish with an authority that has no matching receipt also refuses the push.
    let missing_order = WorkspaceJobOrder::read(
        serde_json::to_vec(&no_auth_json).unwrap().as_slice(),
        "workspace-job",
        "agy",
        &no_auth_lease.to_string(),
        &no_auth_job.to_string(),
        &no_auth_pod.to_string(),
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
    .run_with_publish_authority(missing_order, &EmptyAuthority)
    .unwrap_err();
    assert!(
        err.contains("not found in verification authority"),
        "unexpected error: {err}"
    );
    assert_eq!(
        fixture.remote_ref("refs/heads/feature/agy"),
        fixture.initial_agy_oid,
        "absent authority receipt must leave remote unchanged"
    );

    // Step 5: FORGE_JOB_ACTION=publish backed by supervisor-projected verified-receipt.json
    // pushes to refs/heads/feature/agy via FilePublishReceiptAuthority.
    let publish_lease = Uuid::new_v4();
    let publish_job = Uuid::new_v4();
    let publish_pod = Uuid::new_v4();
    let publish_json = json!({
        "stopped_predecessor": {
            "generation": 1,
            "lease": prepare_lease,
            "job_uid": prepare_job,
            "pod_uid": prepare_pod,
        },
        "generation": 2,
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
    let receipt_file = fixture.receipt_dir.join("verified-receipt.json");
    let authoritative_receipt = VerifiedPublishReceipt {
        receipt_id,
        lease: publish_lease,
        source_lease: prepare_lease,
        target_ref: "refs/heads/feature/agy".into(),
        verification_digest: digest.clone(),
        receipt: receipt.clone(),
    };
    std::fs::write(
        &receipt_file,
        serde_json::to_vec(&authoritative_receipt).unwrap(),
    )
    .unwrap();
    let authority = FilePublishReceiptAuthority::new(&fixture.fs, receipt_file);
    let published = WorkspaceWriterTask {
        git: &fixture.git,
        fs: &fixture.fs,
        checkout: &fixture.checkout,
        evidence: &fixture.evidence,
        remote: fixture.remote.to_str().unwrap(),
        action: "publish",
    }
    .run_with_publish_authority(publish_order, &authority)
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
    assert!(
        WorkspaceCheckout::new(
            &spy,
            &fs,
            PathBuf::from("/tmp/forge-cross-agent-never-touched"),
            "https://github.com/roachmaster/homelab.git".into(),
            assignment.clone(),
        )
        .is_err(),
        "HTTPS remote must be rejected once writer path is pinned to SSH"
    );
    let checkout = WorkspaceCheckout::new(
        &spy,
        &fs,
        PathBuf::from("/tmp/forge-cross-agent-never-touched"),
        "git@github.com:roachmaster/homelab.git".into(),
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
            .publish_verified_ref(&receipt, forbidden, &DenyCheckoutGate)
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
                "receipt_id": Uuid::new_v4(),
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
