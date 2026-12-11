//! Voice-checked `forge-scene` BDD suite for Branch Guardian Slice 3:
//! agent self-push (`FORGE_JOB_ACTION=publish`), per-agent ref scoping,
//! `branch.published` kernel outbox commit, and HMAC-verified `forge-github-observer`
//! front-door ingress (`git.github.event.ingest@1`).

use forge_clients::{
    fs::{FsConfig, FsService, SystemFsClient},
    git::{GitClient, GitError, GitOps, GitPolicy},
    process::{
        boot::Config as ProcessConfig, EnvPolicy, ProcessRequest, StdinPolicy, StdioPolicy,
        SystemProcessClient, TeardownPolicy, TimeoutPolicy,
    },
};
use forge_core::{io_client::IoClient, task::Task};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::{
    branch_publish::{record_branch_published, BranchPublishRecordInput, SOURCE_WORKSPACE_PUBLISH},
    event_delivery::{
        BranchPublishedEvent, DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay,
        PublishReceipt, GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_STREAM,
    },
    github_ingress::{
        accepted_response, compute_hmac_sha256_header, decode, verify_hmac_sha256_header,
        FrontDoorRequest, FrontDoorResponse, GitHubApiRequest, GitHubApiResponse,
        GitHubIngestDispatchPort, GitHubIngestService, GitHubObserver, GitHubObserverConfig,
        GITHUB_EVENT_INGEST_DESTINATION, GITHUB_EVENT_INGEST_KIND, SIGNATURE_HEADER,
    },
    kernel::{
        KernelOutboxAdapter, KernelStoreRequest, KernelStoreResponse, MemoryKernelStore,
        VisibilityBoundary,
    },
    worker::workspace_sync::{
        Assignment, CheckoutError, CheckoutReceipt, PublishAuthorityQuery, PublishGrant,
        SyncAttempt, SyncScope, VerifiedPublishReceipt, WorkspaceCheckout, WorkspaceJobOrder,
        WorkspaceWriterTask, WriterMessage,
    },
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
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

struct BareFixture {
    _root: TempDir,
    remote: PathBuf,
    checkout: PathBuf,
    evidence: PathBuf,
    main_oid: String,
    initial_agy_oid: String,
    prepared: Option<CheckoutReceipt>,
    prep_lease: Uuid,
    prep_job: Uuid,
    prep_pod: Uuid,
}

impl BareFixture {
    fn setup() -> Result<Self, String> {
        let root = TempDir::new("forge-scene-slice3-bare");
        let remote = root.0.join("remote.git");
        let seed = root.0.join("seed");
        let checkout = root.0.join("workspace");
        let evidence = root.0.join("evidence");
        for dir in [&remote, &seed, &checkout, &evidence] {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let git = real_git();
        git.run_bytes(&remote, &["init", "--bare", "--initial-branch=main"])
            .map_err(|e| e.to_string())?;
        git.run_bytes(&seed, &["init", "--initial-branch=main"])
            .map_err(|e| e.to_string())?;
        git.run_bytes(&seed, &["config", "user.name", "BDD Fixture"])
            .map_err(|e| e.to_string())?;
        git.run_bytes(&seed, &["config", "user.email", "bdd@forge.invalid"])
            .map_err(|e| e.to_string())?;
        std::fs::write(seed.join("README.md"), "base\n").map_err(|e| e.to_string())?;
        git.run_bytes(&seed, &["add", "README.md"])
            .map_err(|e| e.to_string())?;
        git.run_bytes(&seed, &["commit", "-m", "initial"])
            .map_err(|e| e.to_string())?;
        let main_oid = git_text(&git, &seed, &["rev-parse", "HEAD"]);
        git.run_bytes(
            &seed,
            &["push", remote.to_str().unwrap(), "HEAD:refs/heads/main"],
        )
        .map_err(|e| e.to_string())?;
        git.run_bytes(
            &seed,
            &[
                "push",
                remote.to_str().unwrap(),
                "HEAD:refs/heads/feature/agy",
            ],
        )
        .map_err(|e| e.to_string())?;
        let initial_agy_oid = git_text(&git, &remote, &["rev-parse", "refs/heads/feature/agy"]);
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
        .map_err(|e| e.to_string())?;
        std::fs::write(checkout.join("bdd_work.txt"), "slice3 bdd commit\n")
            .map_err(|e| e.to_string())?;

        // Prepare checkout to capture a real verified CheckoutReceipt.
        let prep_lease = Uuid::new_v4();
        let prep_job = Uuid::new_v4();
        let prep_pod = Uuid::new_v4();
        let order_json = json!({
            "generation": 1,
            "job_uid": prep_job,
            "pod_uid": prep_pod,
            "assignment": agy_assignment(),
            "lease": prep_lease,
            "kind": "Sync",
            "main": main_oid,
        });
        let order = WorkspaceJobOrder::read(
            serde_json::to_vec(&order_json).unwrap().as_slice(),
            "workspace-job",
            "agy",
            &prep_lease.to_string(),
            &prep_job.to_string(),
            &prep_pod.to_string(),
        )?;
        let fs = real_fs();
        let WriterMessage::Prepared { checkout: receipt } = WorkspaceWriterTask {
            git: &git,
            fs: &fs,
            checkout: &checkout,
            evidence: &evidence,
            remote: remote.to_str().unwrap(),
            action: "prepare",
        }
        .run(order)?
        else {
            return Err("prepare did not produce CheckoutReceipt".into());
        };

        Ok(Self {
            _root: root,
            remote,
            checkout,
            evidence,
            main_oid,
            initial_agy_oid,
            prepared: Some(receipt),
            prep_lease,
            prep_job,
            prep_pod,
        })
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

struct SpyGit {
    policy: GitPolicy,
    calls: AtomicUsize,
}

impl SpyGit {
    fn new() -> Self {
        Self {
            policy: GitPolicy::default(),
            calls: AtomicUsize::new(0),
        }
    }
}

impl GitOps for SpyGit {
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
    fn execute(&self, _: CheckoutReceipt) -> Result<(), String> {
        Err("denied".into())
    }
}

#[derive(Clone, Default)]
struct SpyBroker(Arc<Mutex<Vec<DeliveryEvent>>>);
impl IoClient for SpyBroker {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;
    fn execute(&self, request: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        let mut guard = self.0.lock().unwrap();
        guard.push(request);
        Ok(PublishReceipt {
            stream: GUARDIAN_STREAM.into(),
            sequence: u64::try_from(guard.len()).unwrap(),
        })
    }
}

struct ScriptedGitHub(Mutex<VecDeque<GitHubApiResponse>>);
impl IoClient for ScriptedGitHub {
    type Request = GitHubApiRequest;
    type Response = GitHubApiResponse;
    type Error = String;
    fn execute(&self, _: GitHubApiRequest) -> Result<GitHubApiResponse, String> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(GitHubApiResponse::NotModified))
    }
}

struct FrontDoorDouble {
    hmac_secret: Vec<u8>,
    service: Arc<GitHubIngestService<MemoryKernelStore>>,
    dispatches: Arc<Mutex<Vec<FrontDoorRequest>>>,
}

impl IoClient for FrontDoorDouble {
    type Request = FrontDoorRequest;
    type Response = FrontDoorResponse;
    type Error = String;
    fn execute(&self, request: FrontDoorRequest) -> Result<FrontDoorResponse, String> {
        self.dispatches.lock().unwrap().push(request.clone());
        if request.method != "POST" || request.path != "/forge/v1/dispatch" {
            return Ok(FrontDoorResponse {
                status: 404,
                body: b"{}".to_vec(),
            });
        }
        let dest = request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Forge-Destination"))
            .map(|(_, v)| v.as_str());
        if dest != Some(GITHUB_EVENT_INGEST_DESTINATION) {
            return Ok(FrontDoorResponse {
                status: 400,
                body: b"{}".to_vec(),
            });
        }
        let sig = request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(SIGNATURE_HEADER))
            .map(|(_, v)| v.as_str());
        if verify_hmac_sha256_header(&self.hmac_secret, &request.body, sig).is_err() {
            return Ok(FrontDoorResponse {
                status: 403,
                body: br#"{"error":"invalid_signature"}"#.to_vec(),
            });
        }
        let req_id = request
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Forge-Request-Id"))
            .map(|(_, v)| v.as_str())
            .unwrap_or_default();
        let body: serde_json::Value =
            serde_json::from_slice(&request.body).map_err(|e| e.to_string())?;
        let input = decode(req_id, &body).map_err(|e| e.to_string())?;
        let accepted = self.service.ingest(input).map_err(|e| e.to_string())?;
        let (status, payload) = accepted_response(&accepted);
        Ok(FrontDoorResponse {
            status,
            body: serde_json::to_vec(&payload).unwrap(),
        })
    }
}

#[derive(Default)]
struct World {
    bare: Option<BareFixture>,
    kernel_store: Option<MemoryKernelStore>,
    published_msg: Option<WriterMessage>,
    publish_err: Option<String>,
    delivered_events: Vec<DeliveryEvent>,
    cross_agent_errors: Vec<CheckoutError>,
    spy_git_calls: usize,
    poll_304_emitted: usize,
    poll_total_dispatches: usize,
    rejected_statuses: Vec<u16>,
    hmac_secret: Vec<u8>,
}

struct MemoryPublishAuthority {
    verified: VerifiedPublishReceipt,
}

impl IoClient for MemoryPublishAuthority {
    type Request = PublishAuthorityQuery;
    type Response = Option<VerifiedPublishReceipt>;
    type Error = String;

    fn execute(
        &self,
        request: PublishAuthorityQuery,
    ) -> Result<Option<VerifiedPublishReceipt>, String> {
        if request.receipt_id == self.verified.receipt_id
            && request.lease == self.verified.lease
            && request.scope == self.verified.receipt.attempt.scope
            && request.main_revision == self.verified.receipt.attempt.main_revision
        {
            Ok(Some(self.verified.clone()))
        } else {
            Ok(None)
        }
    }
}

fn steps() -> Steps<World> {
    Steps::<World>::new()
        .given(
            "a workspace writer can publish verified agent commits against a local bare remote",
            |w, _| {
                w.bare = Some(BareFixture::setup()?);
                w.kernel_store = Some(MemoryKernelStore::new(
                    "mission-control",
                    VisibilityBoundary::Internal,
                ));
                Ok(())
            },
        )
        .when("the writer executes a receipt-gated publish for agy", |w, _| {
            let bare = w.bare.as_ref().ok_or("missing bare fixture")?;
            let receipt = bare.prepared.clone().ok_or("missing receipt")?;
            let lease = Uuid::new_v4();
            let job = Uuid::new_v4();
            let pod = Uuid::new_v4();
            let receipt_id = Uuid::new_v4();
            let digest = "a".repeat(64);
            let order_json = json!({
                "stopped_predecessor": {
                    "generation": 1,
                    "lease": bare.prep_lease,
                    "job_uid": bare.prep_job,
                    "pod_uid": bare.prep_pod,
                },
                "generation": 2,
                "job_uid": job,
                "pod_uid": pod,
                "assignment": agy_assignment(),
                "lease": lease,
                "kind": "Publish",
                "main": bare.main_oid,
                "publish": PublishGrant {
                    receipt_id,
                    target_ref: "refs/heads/feature/agy".into(),
                    verification_digest: digest.clone(),
                },
            });
            let order = WorkspaceJobOrder::read(
                serde_json::to_vec(&order_json).unwrap().as_slice(),
                "workspace-job",
                "agy",
                &lease.to_string(),
                &job.to_string(),
                &pod.to_string(),
            )?;
            let authority = MemoryPublishAuthority {
                verified: VerifiedPublishReceipt {
                    receipt_id,
                    lease,
                    source_lease: bare.prep_lease,
                    target_ref: "refs/heads/feature/agy".into(),
                    verification_digest: digest,
                    receipt,
                },
            };
            let git = real_git();
            let fs = real_fs();
            let outcome = WorkspaceWriterTask {
                git: &git,
                fs: &fs,
                checkout: &bare.checkout,
                evidence: &bare.evidence,
                remote: bare.remote.to_str().unwrap(),
                action: "publish",
            }
            .run_with_publish_authority(order, &authority)?;
            if let WriterMessage::Published {
                ref ref_name,
                ref before_oid,
                ref after_oid,
                ref tree_sha,
                ref verification_digest,
            } = outcome
            {
                let store = w.kernel_store.as_ref().unwrap();
                record_branch_published(
                    store,
                    "mission-control",
                    BranchPublishRecordInput {
                        project_alias: "homelab".into(),
                        repository: "roachmaster/homelab".into(),
                        ref_name: ref_name.clone(),
                        before_oid: before_oid.clone(),
                        after_oid: after_oid.clone(),
                        source: SOURCE_WORKSPACE_PUBLISH.into(),
                        agent: Some("agy".into()),
                        actor_id: "forge-ws-agy".into(),
                        tree_sha: Some(tree_sha.clone()),
                        verification_digest: Some(verification_digest.clone()),
                        delivery_id: None,
                    },
                    1_796_970_000_000,
                )
                .map_err(|e| e.to_string())?;
                let broker = SpyBroker::default();
                let relay = OutboxRelay::new(KernelOutboxAdapter::new(store.clone()), broker.clone());
                let count = relay.run_once(16).map_err(|e| e.to_string())?;
                ensure(count == 1, "expected 1 outbox relay delivery")?;
                w.delivered_events = broker.0.lock().unwrap().clone();
            }
            w.published_msg = Some(outcome);
            Ok(())
        })
        .then(
            "the bare remote advances refs/heads/feature/agy to the verified candidate commit",
            |w, _| {
                let bare = w.bare.as_ref().ok_or("missing bare fixture")?;
                let receipt = bare.prepared.as_ref().ok_or("missing receipt")?;
                let remote_oid =
                    git_text(&real_git(), &bare.remote, &["rev-parse", "refs/heads/feature/agy"]);
                ensure(
                    remote_oid == receipt.candidate && remote_oid != bare.initial_agy_oid,
                    "bare remote feature/agy did not advance to candidate",
                )
            },
        )
        .then(
            "one branch.published guardian wakeup is delivered from the kernel outbox",
            |w, _| {
                let bare = w.bare.as_ref().ok_or("missing bare fixture")?;
                let receipt = bare.prepared.as_ref().ok_or("missing receipt")?;
                ensure(
                    w.delivered_events.len() == 1
                        && w.delivered_events[0].stream() == GUARDIAN_STREAM
                        && w.delivered_events[0].subject() == GUARDIAN_MAIN_EVALUATE_SUBJECT
                        && w.delivered_events[0].kind
                            == DeliveryKind::BranchPublished(BranchPublishedEvent {
                                repository: "roachmaster/homelab".into(),
                                ref_name: "refs/heads/feature/agy".into(),
                                before_oid: bare.initial_agy_oid.clone(),
                                after_oid: receipt.candidate.clone(),
                                source: SOURCE_WORKSPACE_PUBLISH.into(),
                                agent: Some("agy".into()),
                            }),
                    "expected canonical branch.published wakeup in kernel outbox",
                )
            },
        )
        .when(
            "the writer attempts a publish without a verified receipt",
            |w, _| {
                let bare = w.bare.as_ref().ok_or("missing bare fixture")?;
                let lease = Uuid::new_v4();
                let job = Uuid::new_v4();
                let pod = Uuid::new_v4();
                let order_json = json!({
                    "stopped_predecessor": {
                        "generation": 1,
                        "lease": bare.prep_lease,
                        "job_uid": bare.prep_job,
                        "pod_uid": bare.prep_pod,
                    },
                    "generation": 2,
                    "job_uid": job,
                    "pod_uid": pod,
                    "assignment": agy_assignment(),
                    "lease": lease,
                    "kind": "Publish",
                    "main": bare.main_oid,
                });
                let order = WorkspaceJobOrder::read(
                    serde_json::to_vec(&order_json).unwrap().as_slice(),
                    "workspace-job",
                    "agy",
                    &lease.to_string(),
                    &job.to_string(),
                    &pod.to_string(),
                )?;
                let git = real_git();
                let fs = real_fs();
                w.publish_err = WorkspaceWriterTask {
                    git: &git,
                    fs: &fs,
                    checkout: &bare.checkout,
                    evidence: &bare.evidence,
                    remote: bare.remote.to_str().unwrap(),
                    action: "publish",
                }
                .run(order)
                .err();
                Ok(())
            },
        )
        .then(
            "the publish order is refused and the remote feature ref stays unchanged",
            |w, _| {
                let bare = w.bare.as_ref().ok_or("missing bare fixture")?;
                let remote_oid =
                    git_text(&real_git(), &bare.remote, &["rev-parse", "refs/heads/feature/agy"]);
                ensure(
                    w.publish_err.is_some() && remote_oid == bare.initial_agy_oid,
                    "unverified publish should fail and leave bare remote unchanged",
                )
            },
        )
        .given(
            "a workspace writer can enforce compiled-in per-agent refspec scoping",
            |_, _| Ok(()),
        )
        .when(
            "the agy writer attempts to publish to refs/heads/feature/codex or refs/heads/main",
            |w, _| {
                let spy = SpyGit::new();
                let fs = real_fs();
                let checkout = WorkspaceCheckout::new(
                    &spy,
                    &fs,
                    PathBuf::from("/tmp/forge-bdd-never-touched"),
                    "https://github.com/roachmaster/homelab.git".into(),
                    agy_assignment(),
                )
                .map_err(|e| format!("{e:?}"))?;
                let receipt = CheckoutReceipt {
                    attempt: SyncAttempt {
                        scope: agy_assignment().scope,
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
                for target in ["refs/heads/feature/codex", "refs/heads/main"] {
                    let err = checkout
                        .publish_verified_ref(&receipt, target, &DenyGate)
                        .unwrap_err();
                    w.cross_agent_errors.push(err);
                }
                w.spy_git_calls = spy.calls.load(Ordering::SeqCst);
                Ok(())
            },
        )
        .then(
            "the push is refused locally with zero Git subprocess executions",
            |w, _| {
                ensure(
                    w.spy_git_calls == 0
                        && w.cross_agent_errors.len() == 2
                        && w.cross_agent_errors
                            .iter()
                            .all(|e| matches!(e, CheckoutError::CrossAgentRefRefused { .. })),
                    "cross-agent/main publish must refuse locally with zero Git calls",
                )
            },
        )
        .given(
            "a GitHub observer can poll refs with ETag headers and emit HMAC-signed front-door ingests",
            |w, _| {
                w.kernel_store = Some(MemoryKernelStore::new(
                    "mission-control",
                    VisibilityBoundary::Internal,
                ));
                w.hmac_secret = b"bdd-observer-hmac-secret-01".to_vec();
                Ok(())
            },
        )
        .when(
            "an internal agy publish is followed by a 200 ETag poll and a 304 ETag poll",
            |w, _| {
                let store = w.kernel_store.as_ref().unwrap();
                let agy_oid = "a".repeat(40);
                record_branch_published(
                    store,
                    "mission-control",
                    BranchPublishRecordInput {
                        project_alias: "homelab".into(),
                        repository: "roachmaster/homelab".into(),
                        ref_name: "refs/heads/feature/agy".into(),
                        before_oid: "1".repeat(40),
                        after_oid: agy_oid.clone(),
                        source: SOURCE_WORKSPACE_PUBLISH.into(),
                        agent: Some("agy".into()),
                        actor_id: "forge-ws-agy".into(),
                        tree_sha: Some("b".repeat(40)),
                        verification_digest: Some("c".repeat(64)),
                        delivery_id: None,
                    },
                    1_796_971_000_000,
                )
                .map_err(|e| e.to_string())?;

                let service = Arc::new(
                    GitHubIngestService::with_clock(
                        "mission-control",
                        BTreeSet::from(["homelab".into()]),
                        BTreeSet::from(["roachmaster/homelab".into()]),
                        store.clone(),
                        Arc::new(|| 1_796_971_005_000),
                    )
                    .map_err(|e| e.to_string())?,
                );
                let dispatches = Arc::new(Mutex::new(Vec::new()));
                let front_door = FrontDoorDouble {
                    hmac_secret: w.hmac_secret.clone(),
                    service,
                    dispatches: dispatches.clone(),
                };
                let github = ScriptedGitHub(Mutex::new(VecDeque::from([
                    GitHubApiResponse::Refs {
                        etag: Some("\"etag-bdd-1\"".into()),
                        refs: BTreeMap::from([
                            ("refs/heads/feature/agy".into(), agy_oid),
                            ("refs/heads/main".into(), "2".repeat(40)),
                        ]),
                    },
                    GitHubApiResponse::NotModified,
                ])));
                let mut observer = GitHubObserver::new(
                    GitHubObserverConfig {
                        repository: "roachmaster/homelab".into(),
                        project_alias: "homelab".into(),
                        bearer_token: "bdd-token".into(),
                        hmac_secret: w.hmac_secret.clone(),
                        emit_initial_baseline: true,
                    },
                    github,
                    front_door,
                )
                .map_err(|e| e.to_string())?;
                let p1 = observer.poll_once().map_err(|e| e.to_string())?;
                let p2 = observer.poll_once().map_err(|e| e.to_string())?;
                ensure(p1.emitted == 2 && p2.not_modified, "unexpected poll results")?;
                w.poll_304_emitted = p2.emitted;
                w.poll_total_dispatches = dispatches.lock().unwrap().len();
                Ok(())
            },
        )
        .then(
            "the 304 poll emits zero dispatches and the kernel outbox holds only deduplicated wakeups",
            |w, _| {
                let store = w.kernel_store.as_ref().unwrap();
                let KernelStoreResponse::OutboxReserved(rows) = store
                    .execute(KernelStoreRequest::ReserveOutbox {
                        relay_session: Uuid::new_v4(),
                        limit: 16,
                        lease_ttl_secs: 30,
                        now_unix_ms: 1_796_971_010_000,
                    })
                    .map_err(|e| e.to_string())?
                else {
                    return Err("expected OutboxReserved".into());
                };
                ensure(
                    w.poll_304_emitted == 0 && w.poll_total_dispatches == 2 && rows.len() == 2,
                    "expected 0 dispatches on 304 and exactly 2 deduplicated kernel outbox rows",
                )
            },
        )
        .given(
            "the git.github.event.ingest front door can verify X-Hub-Signature-256 HMAC signatures",
            |w, _| {
                w.kernel_store = Some(MemoryKernelStore::new(
                    "mission-control",
                    VisibilityBoundary::Internal,
                ));
                w.hmac_secret = b"bdd-front-door-hmac-secret-02".to_vec();
                Ok(())
            },
        )
        .when(
            "an unsigned emission and a wrong-HMAC emission arrive for refs/heads/main",
            |w, _| {
                let store = w.kernel_store.as_ref().unwrap();
                let service = Arc::new(
                    GitHubIngestService::with_clock(
                        "mission-control",
                        BTreeSet::from(["homelab".into()]),
                        BTreeSet::from(["roachmaster/homelab".into()]),
                        store.clone(),
                        Arc::new(|| 1_796_972_000_000),
                    )
                    .map_err(|e| e.to_string())?,
                );
                let front_door = FrontDoorDouble {
                    hmac_secret: w.hmac_secret.clone(),
                    service,
                    dispatches: Arc::new(Mutex::new(Vec::new())),
                };
                let body = serde_json::to_vec(&json!({
                    "kind": GITHUB_EVENT_INGEST_KIND,
                    "request_id": "req-bdd-reject",
                    "delivery_id": "etag-bdd-reject",
                    "project_alias": "homelab",
                    "repository": "roachmaster/homelab",
                    "ref_name": "refs/heads/main",
                    "before_oid": "1".repeat(40),
                    "after_oid": "2".repeat(40),
                    "source": "etag_poll",
                    "etag": "\"etag-reject\""
                }))
                .unwrap();
                let wrong_sig = compute_hmac_sha256_header(b"wrong-secret-99", &body)
                    .map_err(|e| e.to_string())?;
                for sig in [None, Some(wrong_sig)] {
                    let mut headers = vec![
                        ("Forge-Envelope-Version".into(), "1".into()),
                        ("Forge-Contract-Version".into(), "1".into()),
                        (
                            "Forge-Destination".into(),
                            GITHUB_EVENT_INGEST_DESTINATION.into(),
                        ),
                        ("Forge-Request-Id".into(), "req-bdd-reject".into()),
                    ];
                    if let Some(s) = sig {
                        headers.push((SIGNATURE_HEADER.into(), s));
                    }
                    let resp = front_door.execute(FrontDoorRequest {
                        method: "POST".into(),
                        path: "/forge/v1/dispatch".into(),
                        headers,
                        body: body.clone(),
                    })?;
                    w.rejected_statuses.push(resp.status);
                }
                Ok(())
            },
        )
        .then(
            "both emissions are rejected and zero kernel outbox records are created",
            |w, _| {
                let store = w.kernel_store.as_ref().unwrap();
                let KernelStoreResponse::OutboxReserved(rows) = store
                    .execute(KernelStoreRequest::ReserveOutbox {
                        relay_session: Uuid::new_v4(),
                        limit: 16,
                        lease_ttl_secs: 30,
                        now_unix_ms: 1_796_972_005_000,
                    })
                    .map_err(|e| e.to_string())?
                else {
                    return Err("expected OutboxReserved".into());
                };
                ensure(
                    w.rejected_statuses == vec![403, 403] && rows.is_empty(),
                    "unsigned and wrong-HMAC emissions must both return 403 with zero outbox rows",
                )
            },
        )
}

#[test]
fn branch_guardian_slice3_publish_and_ingress_scenarios() {
    let report = verify(
        include_str!("../features/branch_guardian_slice3.feature"),
        &steps(),
    )
    .expect("Branch Guardian Slice 3 BDD scenarios failed");
    assert_eq!(report.scenarios, 5);
}
