//! Comprehensive behavioral unit/component tests for `native_jenkins`
//! (`run_loop`, `publish`, `prepare`, `spool`, `stage_evidence`, `factory`, `mod`).

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use crate::canonical::sha256_hex;
use crate::publication::artifact_source::GitArtifactGitPort;
use crate::publication::ci_contract::{CiGateContractFactory, LEGACY_PROFILE, SCOPED_PROFILE};
use crate::publication::ci_phases::EVENT_PROFILE;
use crate::publication::durable_files::{durable_json, effective_uid, read_private};
use crate::publication::merge::MergeNativeCiPort;
use crate::publication::publication_clients::{
    branch_name, CommandExecutor, GitHubPullRequestClient, GitRepositoryProvider, ProviderError,
    PublicationError, PublicationResult,
};
use crate::publication::publication_config::parse_config;
use crate::publication::trusted_delivery::{
    native_action_id, DeliveryConfig, DeliveryError, DeliveryResult, MemoryCiVerifier,
    RequireLease, SourceArtifactRejected,
};
use crate::publication::trusted_delivery_provider::TrustedDeliveryPort;
use crate::publication::verification::gate_manifest_sha256;
use crate::worker::agent_branch::{
    BranchError, BranchOwnershipConflictError, BranchReservation,
};
use crate::worker::config::parse_config as parse_worker_config;
use crate::worker::error::WorkerError;
use crate::worker::lease::Lease;
use crate::worker::ports_runtime::SupervisorPort;
use crate::worker::review_candidate::ReviewedCandidateProvider;
use crate::worker::review_job::gate_source_digest;
use crate::worker::review_ports::{ChecksPort, HostedChecksPort, NativeCiPort};
use crate::worker::types::{Invocation, StopProof};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::run_loop::self_current;
use super::*;

const WORKFLOW_ID: &str = "11111111-1111-4111-8111-111111111111";
const CORR_ID: &str = "22222222-2222-4222-8222-222222222222";
const EVENT_ID: &str = "33333333-3333-4333-8333-333333333333";
const AGENT_EVENT_ID: &str = "44444444-4444-4444-8444-444444444444";
const TASK_ID: &str = "55555555-5555-4555-8555-555555555555";
const PUB_ID: &str = "66666666-6666-4666-8666-666666666666";
const REVIEW_ID: &str = "77777777-7777-4777-8777-777777777777";
const ATTEMPT_ID: &str = "88888888-8888-4888-8888-888888888888";
const ACTION_ID: &str = "10000000-0000-4000-8000-000000000001";

#[derive(Clone)]
struct SharedExec {
    state: Arc<Mutex<ExecState>>,
}

struct ExecState {
    head: String,
    tree: String,
    remote_head: Option<String>,
    push_fail: bool,
    push_sets_remote_even_on_fail: bool,
    ls_tree_raw: Vec<u8>,
    bundle_heads: Option<String>,
    bundle_verify_fail: bool,
    pr_response: Option<Value>,
}

impl SharedExec {
    fn new(head: &str, tree: &str) -> Self {
        Self {
            state: Arc::new(Mutex::new(ExecState {
                head: head.to_string(),
                tree: tree.to_string(),
                remote_head: None,
                push_fail: false,
                push_sets_remote_even_on_fail: false,
                ls_tree_raw: format!("100644 blob {}\tREADME.md\0", "c".repeat(40)).into_bytes(),
                bundle_heads: None,
                bundle_verify_fail: false,
                pr_response: None,
            })),
        }
    }
}

impl CommandExecutor for SharedExec {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout_seconds: f64,
    ) -> PublicationResult<Vec<u8>> {
        let mut st = self.state.lock().unwrap();
        if argv.first().map(String::as_str) == Some("gh")
            || argv.iter().any(|a| a.contains("repos/"))
        {
            return match &st.pr_response {
                Some(v) => Ok(serde_json::to_vec(v).unwrap()),
                None => Err(PublicationError::new("pr_not_scripted")),
            };
        }
        if argv.iter().any(|a| a == "ls-remote") {
            let r = argv.last().map(String::as_str).unwrap_or("refs/heads/main");
            return Ok(st
                .remote_head
                .as_ref()
                .map(|h| format!("{h}\t{r}\n").into_bytes())
                .unwrap_or_default());
        }
        if argv.iter().any(|a| a == "push") {
            if st.push_fail {
                if st.push_sets_remote_even_on_fail {
                    st.remote_head = Some(st.head.clone());
                }
                return Err(PublicationError::new("push_rejected"));
            }
            st.remote_head = Some(st.head.clone());
            return Ok(Vec::new());
        }
        if argv.iter().any(|a| a == "ls-tree") {
            return Ok(st.ls_tree_raw.clone());
        }
        if argv.iter().any(|a| a.ends_with("^{tree}")) {
            return Ok(format!("{}\n", st.tree).into_bytes());
        }
        if argv.iter().any(|a| a == "rev-parse") {
            return Ok(format!("{}\n", st.head).into_bytes());
        }
        if argv.iter().any(|a| a == "cat-file") {
            return Ok(b"commit 0\n".to_vec());
        }
        if argv.iter().any(|a| a == "list-heads") {
            return Ok(st
                .bundle_heads
                .as_deref()
                .unwrap_or("")
                .as_bytes()
                .to_vec());
        }
        if argv.iter().any(|a| a == "verify") && argv.iter().any(|a| a == "bundle") {
            if st.bundle_verify_fail {
                return Err(PublicationError::new("bundle_corrupt"));
            }
            return Ok(Vec::new());
        }
        if argv.iter().any(|a| a == "create") && argv.iter().any(|a| a == "bundle") {
            if let Some(bundle) = argv.iter().find(|a| a.ends_with(".bundle")) {
                std::fs::write(bundle, b"bundle-bytes").unwrap();
            }
            return Ok(Vec::new());
        }
        Ok(Vec::new())
    }
}

struct DummyGitPort;
impl GitArtifactGitPort for DummyGitPort {
    fn run_git(&self, _: &Path, _: &[&str], _: f64) -> Result<Vec<u8>, String> {
        Ok(Vec::new())
    }
}

#[derive(Clone)]
struct RecordingStore {
    state: Arc<Mutex<StoreState>>,
}

struct StoreState {
    active: bool,
    state_name: String,
    renew_replies: VecDeque<PublicationResult<bool>>,
    default_renew: bool,
    candidate_override: Option<String>,
    binding_error: Option<String>,
    branch_event: Value,
    agent_branch_event: Value,
    task_scope: Option<Value>,
    stage_evidence_calls: Vec<(Value, Vec<Value>)>,
}

impl RecordingStore {
    fn new(active: bool) -> Self {
        Self {
            state: Arc::new(Mutex::new(StoreState {
                active,
                state_name: if active { "running" } else { "completed" }.into(),
                renew_replies: VecDeque::new(),
                default_renew: true,
                candidate_override: None,
                binding_error: None,
                branch_event: json!({"event_id": EVENT_ID, "correlation_id": CORR_ID}),
                agent_branch_event: json!({"event_id": AGENT_EVENT_ID, "correlation_id": CORR_ID}),
                task_scope: None,
                stage_evidence_calls: Vec::new(),
            })),
        }
    }
}

impl NativeCiStorePort for RecordingStore {
    fn review_renew(&mut self, _: &Value) -> PublicationResult<bool> {
        let mut st = self.state.lock().unwrap();
        st.renew_replies
            .pop_front()
            .unwrap_or(Ok(st.default_renew))
    }

    fn native_ci_acquire_context(&mut self, job: &Value) -> PublicationResult<Value> {
        let st = self.state.lock().unwrap();
        Ok(json!({
            "active": st.active,
            "owner_id": job["owner_id"],
            "project_alias": job["project_alias"],
            "task_id": job["task_id"],
            "attempt_id": job["attempt_id"],
            "review_id": job["review_id"],
            "workflow_id": WORKFLOW_ID,
            "correlation_id": CORR_ID,
        }))
    }

    fn native_ci_binding(&mut self, scope: &Value) -> PublicationResult<Value> {
        let st = self.state.lock().unwrap();
        if let Some(code) = &st.binding_error {
            return Err(PublicationError::new(code));
        }
        let mut resp = scope.clone();
        resp["active"] = json!(st.active);
        resp["state"] = json!(st.state_name);
        if let Some(cand) = &st.candidate_override {
            resp["candidate_commit"] = json!(cand);
        }
        Ok(resp)
    }

    fn native_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(self.state.lock().unwrap().branch_event.clone())
    }

    fn native_agent_branch_published(&mut self, _: &Value, _: &Value) -> PublicationResult<Value> {
        Ok(self.state.lock().unwrap().agent_branch_event.clone())
    }

    fn task_branch_scope(&mut self, _: &str, _: &str) -> PublicationResult<Option<Value>> {
        Ok(self.state.lock().unwrap().task_scope.clone())
    }

    fn record_jenkins_stage_evidence(
        &mut self,
        evidence: &Value,
        chunks: &[Value],
    ) -> PublicationResult<Value> {
        self.state
            .lock()
            .unwrap()
            .stage_evidence_calls
            .push((evidence.clone(), chunks.to_vec()));
        Ok(json!({"recorded": true}))
    }
}

enum TransportStep {
    Observe(DeliveryResult<Value>),
    ObserveInvokeLease(DeliveryResult<Value>),
    Cancel(DeliveryResult<Value>),
}

#[derive(Clone)]
struct ScriptedTransport {
    steps: Arc<Mutex<VecDeque<TransportStep>>>,
    observe_count: Arc<AtomicUsize>,
    cancel_count: Arc<AtomicUsize>,
}

impl ScriptedTransport {
    fn new(steps: Vec<TransportStep>) -> Self {
        Self {
            steps: Arc::new(Mutex::new(steps.into())),
            observe_count: Arc::new(AtomicUsize::new(0)),
            cancel_count: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl VerificationTransport for ScriptedTransport {
    fn observe(
        &mut self,
        _: &mut TrustedDeliveryPort,
        _: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        self.observe_count.fetch_add(1, Ordering::SeqCst);
        match self.steps.lock().unwrap().pop_front() {
            Some(TransportStep::Observe(res)) => res,
            Some(TransportStep::ObserveInvokeLease(res)) => {
                require_lease()?;
                res
            }
            _ => panic!("unexpected observe in ScriptedTransport"),
        }
    }

    fn cancel(
        &mut self,
        _: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        self.cancel_count.fetch_add(1, Ordering::SeqCst);
        require_lease()?;
        match self.steps.lock().unwrap().pop_front() {
            Some(TransportStep::Cancel(res)) => res,
            None => Ok(json!({
                "status": "cancelled",
                "receipt": {
                    "provider": "jenkins",
                    "target_action_id": request["target_action_id"],
                    "process_started": false,
                    "cleanup_confirmed": true,
                }
            })),
            _ => panic!("unexpected cancel step in ScriptedTransport"),
        }
    }
}

struct OkSup;
impl SupervisorPort for OkSup {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }
    fn argv(&mut self, _: &Lease, _: &Invocation) -> Result<Vec<String>, WorkerError> {
        Ok(Vec::new())
    }
    fn proof(&mut self, _: &str) -> Result<StopProof, WorkerError> {
        Err(WorkerError::result_mismatch())
    }
    fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
        Ok(StopProof {
            unit_name: unit.to_string(),
            scope_stopped: true,
            source: "stub".into(),
            checked_at: "2026-01-01T00:00:00Z".into(),
        })
    }
}

#[derive(Clone)]
struct RecordingBranchProvider {
    state: Arc<Mutex<BranchProvState>>,
}

struct BranchProvState {
    persistent: bool,
    acquire_result: Result<Option<BranchReservation>, BranchError>,
    scope_for_job: Option<Value>,
    branch_name: String,
    cache_syncs: Vec<(String, String, String, String)>,
}

fn make_reservation(branch_name: &str, profile: &str, head_commit_sha: Option<String>) -> BranchReservation {
    BranchReservation {
        project_alias: "homelab".into(),
        agent_profile: profile.into(),
        branch_name: branch_name.into(),
        branch_scope: "branch".into(),
        scope_kind: "task".into(),
        scope_id: TASK_ID.into(),
        root_task_id: TASK_ID.into(),
        task_id: TASK_ID.into(),
        reservation_epoch: 3,
        head_commit_sha,
        active_candidate_commit: None,
        active_pr_url: None,
        reentrant: false,
        reservation_blocker: None,
    }
}

impl RecordingBranchProvider {
    fn persistent(branch_name: &str, profile: &str) -> Self {
        Self {
            state: Arc::new(Mutex::new(BranchProvState {
                persistent: true,
                acquire_result: Ok(Some(make_reservation(branch_name, profile, None))),
                scope_for_job: Some(json!({"agent_profile": profile})),
                branch_name: branch_name.into(),
                cache_syncs: Vec::new(),
            })),
        }
    }
}

impl BranchProviderObject for RecordingBranchProvider {
    fn persistent_enabled(&self) -> bool {
        self.state.lock().unwrap().persistent
    }
    fn acquire(
        &mut self,
        _: &Value,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Option<BranchReservation>, BranchError> {
        self.state.lock().unwrap().acquire_result.clone()
    }
    fn resolve_scope_for_job(&mut self, _: &Value) -> Result<Option<Value>, BranchError> {
        Ok(self.state.lock().unwrap().scope_for_job.clone())
    }
    fn branch_for_profile(&self, _: &str, _: &str) -> Result<String, BranchError> {
        Ok(self.state.lock().unwrap().branch_name.clone())
    }
    fn record_cache_sync(
        &mut self,
        project_alias: &str,
        agent_profile: &str,
        branch_name: &str,
        cache_status: &str,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Value, BranchError> {
        self.state.lock().unwrap().cache_syncs.push((
            project_alias.to_string(),
            agent_profile.to_string(),
            branch_name.to_string(),
            cache_status.to_string(),
        ));
        Ok(json!({"ok": true}))
    }
    fn record_publication(
        &mut self,
        _: &BranchReservation,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
    ) -> Result<Value, BranchError> {
        Ok(json!({}))
    }
    fn reconcile_reservations(
        &mut self,
        _: &mut GitHubPullRequestClient,
        _: &HashSet<String>,
    ) -> Result<Value, BranchError> {
        Ok(json!({}))
    }
}

fn build_harness(
    root: &Path,
    profile: &str,
    head: &str,
    tree: &str,
) -> (
    NativeJenkinsVerification,
    RecordingStore,
    SharedExec,
    ScriptedTransport,
) {
    let worker = parse_worker_config(&json!({
        "worker_id": "worker-1",
        "owner": "fixture-owner",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": effective_uid(), "gid": 1001, "home": root.join("home")},
        "workspace_root": root.join("workspaces"),
        "state_root": root.join("state"),
        "projects": {"homelab": root.join("repo")},
        "profiles": {
            "codex-primary": {"backend": "codex", "model": "fixture", "modes": ["plan", "review", "implement"], "branch": "feature/codex"}
        },
        "binaries": {"codex": "/usr/bin/false"},
        "autonomous_projects": ["homelab"],
    }))
    .unwrap();
    let mut pub_cfg = parse_config(
        &json!({
            "worker_config": root.join("w.json"),
            "repositories": {"homelab": "fixture/project"},
            "github_config_dir": root.join("home/.config/gh"),
        }),
        &worker,
        None,
    )
    .unwrap();
    let deliv_cfg = DeliveryConfig::parse(&json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("deliv-state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("home/.config/gh"),
        "ci_service": {"endpoint": "http://127.0.0.1:8792", "token_file": root.join("ci.token")},
        "verifier": "/etc/hosts",
        "verification_profile": profile,
    }))
    .unwrap();
    std::fs::create_dir_all(&deliv_cfg.state_root).unwrap();
    std::fs::create_dir_all(&deliv_cfg.spool_root).unwrap();
    std::fs::create_dir_all(&deliv_cfg.results_root).unwrap();
    std::fs::write(
        &deliv_cfg.ci_service.token_file,
        "0123456789abcdef0123456789abcdef\n",
    )
    .unwrap();
    std::fs::set_permissions(&deliv_cfg.ci_service.token_file, PermissionsExt::from_mode(0o600))
        .unwrap();

    let contract = CiGateContractFactory::new(profile).unwrap().create();
    if profile != LEGACY_PROFILE {
        let plan = contract.plan("detached").unwrap();
        pub_cfg.checks = plan.checks.clone();
        pub_cfg.required_hosted_checks = plan.required_hosted_checks();
        pub_cfg.jenkins_verification_profile = profile.to_string();
    }

    let store = RecordingStore::new(true);
    let exec = SharedExec::new(head, tree);
    let transport = ScriptedTransport::new(Vec::new());
    let mut nj = NativeJenkinsVerification::new(
        pub_cfg.clone(),
        Box::new(store.clone()),
        GitRepositoryProvider::new(pub_cfg.clone(), Box::new(exec.clone()), None, None),
        ReviewedCandidateProvider::new(
            pub_cfg.state_root().join("reviews"),
            json!(pub_cfg.checks),
            json!(pub_cfg.required_hosted_checks),
            profile.to_string(),
            BTreeMap::from([("homelab".to_string(), root.join("repo"))]),
            Box::new(GitRepositoryProvider::new(
                pub_cfg.clone(),
                Box::new(exec.clone()),
                None,
                None,
            )),
            None,
        ),
        TrustedDeliveryPort::new(
            deliv_cfg,
            Box::new(MemoryCiVerifier::new()),
            Box::new(exec.clone()),
            None,
        ),
        Box::new(OkSup),
    )
    .unwrap();
    nj.transport = Box::new(transport.clone());
    nj.set_wait(Box::new(|_| {}));
    (nj, store, exec, transport)
}

fn make_job(nj: &NativeJenkinsVerification, head: &str, base: &str) -> Value {
    let gate_tree = BTreeMap::new();
    let gate_source = gate_source_digest(&gate_tree, &nj.contract.profile);
    let native_gate = gate_manifest_sha256(
        &json!(nj.config.checks),
        &json!(nj.config.required_hosted_checks),
        Some(&json!(gate_source)),
    );
    let plan = nj.contract.plan("detached").unwrap();
    json!({
        "publication_id": PUB_ID,
        "target_publication_id": PUB_ID,
        "review_id": REVIEW_ID,
        "source_review_id": REVIEW_ID,
        "task_id": TASK_ID,
        "attempt_id": ATTEMPT_ID,
        "workflow_id": WORKFLOW_ID,
        "correlation_id": CORR_ID,
        "owner_id": "fixture-owner",
        "project_alias": "homelab",
        "branch_publication_id": REVIEW_ID,
        "candidate_commit": head,
        "integration_base": base,
        "gate_manifest_sha256": native_gate,
        "pr_url": "https://github.com/fixture/project/pull/42",
        "policy": {"required_hosted_checks": plan.logical_checks},
        "author_attempt": {"review_id": REVIEW_ID},
    })
}

fn make_binding(nj: &NativeJenkinsVerification, head: &str, tree: &str, base: &str, branch_scope: &str) -> Value {
    let plan = nj.contract.plan(branch_scope).unwrap();
    let mut request = json!({
        "owner_id": "fixture-owner",
        "project_alias": "homelab",
        "task_id": TASK_ID,
        "attempt_id": ATTEMPT_ID,
        "review_id": REVIEW_ID,
        "workflow_id": WORKFLOW_ID,
        "correlation_id": CORR_ID,
        "action_id": ACTION_ID,
        "prepare_action_id": Uuid::new_v5(&Uuid::parse_str(ACTION_ID).unwrap(), b"candidate-bundle").to_string(),
        "candidate_commit": head,
        "candidate_tree": tree,
        "integration_base": base,
        "branch_scope": branch_scope,
        "source_branch": "feature/codex",
        "gate_manifest_sha256": "e".repeat(64),
    });
    if nj.contract.profile != LEGACY_PROFILE {
        request["verification_profile"] = json!(nj.contract.profile);
    }
    let mut binding = json!({
        "version": nj.version,
        "scope": {
            "owner_id": "fixture-owner",
            "project_alias": "homelab",
            "task_id": TASK_ID,
            "attempt_id": ATTEMPT_ID,
            "review_id": REVIEW_ID,
            "workflow_id": WORKFLOW_ID,
            "correlation_id": CORR_ID,
        },
        "request": request,
        "native_gate_manifest_sha256": "d".repeat(64),
        "jenkins_gate_source_sha256": "d".repeat(64),
        "verifier_sha256": sha256_hex(&read_private(Path::new("/etc/hosts"), 65536, Some(0)).unwrap()),
        "transport_sha256": nj.transport_digest().unwrap(),
    });
    if nj.contract.profile != LEGACY_PROFILE {
        binding["logical_checks"] = json!(plan.logical_checks);
        binding["policy_required_hosted_checks"] = json!(plan.logical_checks);
    }
    binding
}

fn passing_checks_json(commands: &[Vec<String>]) -> Vec<Value> {
    commands
        .iter()
        .enumerate()
        .map(|(i, argv)| json!({"index": i, "argv": argv, "returncode": 0}))
        .collect()
}

fn open_pr_payload(_nj: &NativeJenkinsVerification, _job: &Value, head: &str, branch: &str) -> Value {
    json!({
        "number": 42,
        "state": "open",
        "merged_at": null,
        "head": {"sha": head, "ref": branch, "repo": {"full_name": "fixture/project"}},
        "base": {"ref": "main", "repo": {"full_name": "fixture/project"}},
        "html_url": "https://github.com/fixture/project/pull/42",
    })
}

#[test]
fn run_loop_covers_pending_pass_unclean_failure_lease_loss_deadline_and_transport_error() {
    let root = std::env::temp_dir().join(format!("q17-nj-runloop-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let base = "c".repeat(40);

    let (mut nj, store, _exec, transport) = build_harness(&root, LEGACY_PROFILE, &head, &tree);
    let job = make_job(&nj, &head, &base);
    let binding = make_binding(&nj, &head, &tree, &base, "detached");
    let action_dir = nj.directory(ACTION_ID).unwrap();
    std::fs::create_dir_all(&action_dir).unwrap();
    durable_json(&action_dir.join("native-binding.json"), &binding, 0o600).unwrap();

    // 1) pending -> listen_scope drain fires -> passed with cleanup_confirmed=true
    let now = Arc::new(Mutex::new(10.0_f64));
    let now_c = now.clone();
    nj.set_clock(Box::new(move || *now_c.lock().unwrap()));
    let drain_hits = Arc::new(AtomicUsize::new(0));
    let drain_hits_c = drain_hits.clone();
    let passed_result = json!({
        "status": "passed",
        "summary": "ok",
        "receipt": {
            "build_number": 7,
            "queue_id": 9,
            "cleanup_confirmed": true,
            "checks": passing_checks_json(&nj.config.checks),
        }
    });
    {
        let mut q = transport.steps.lock().unwrap();
        q.push_back(TransportStep::ObserveInvokeLease(Ok(json!({"status": "pending"}))));
        q.push_back(TransportStep::ObserveInvokeLease(Ok(passed_result.clone())));
    }
    let stop = AtomicBool::new(false);
    {
        let mut scope = nj.listen_scope(Box::new(move || {
            drain_hits_c.fetch_add(1, Ordering::SeqCst);
        }));
        let mut st = scope.owner().take_store();
        let report = scope
            .owner()
            .run_loop(&job, &binding, &mut st, &stop, 100.0)
            .unwrap();
        scope.owner().store = st;
        assert!(report.checks_passed);
        assert_eq!(
            report.summary,
            "Jenkins completed all fixed exact-source checks."
        );
    }
    assert_eq!(drain_hits.load(Ordering::SeqCst), 1);
    assert!(nj.drain.is_none());
    assert!(action_dir.join("observation.json").exists());

    // 2) passed with cleanup_confirmed=false -> triggers cancel_wait and fails with verification_scope_unstopped
    let unclean_result = json!({
        "status": "passed",
        "summary": "unclean",
        "receipt": {
            "build_number": 8,
            "cleanup_confirmed": false,
            "checks": passing_checks_json(&nj.config.checks),
        }
    });
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(unclean_result)));
    let mut st = nj.take_store();
    let err = nj.run_loop(&job, &binding, &mut st, &stop, 100.0).unwrap_err();
    nj.store = st;
    let NativeRunError::Failure(failure) = err else {
        panic!("expected VerificationFailure for unclean pass");
    };
    assert_eq!(failure.report.code, "verification_scope_unstopped");
    assert!(!failure.report.checks_passed);
    assert!(action_dir.join("cancel-observation.json").exists());

    // 3) failed result -> NativeRunError::Failure with build reference prefix
    let failed_result = json!({
        "status": "failed",
        "summary": "unit tests failed",
        "receipt": {
            "build_number": 9,
            "cleanup_confirmed": true,
            "checks": [{"index": 0, "argv": nj.config.checks[0], "returncode": 1}],
        }
    });
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(failed_result)));
    let mut st = nj.take_store();
    let err = nj.run_loop(&job, &binding, &mut st, &stop, 100.0).unwrap_err();
    nj.store = st;
    let NativeRunError::Failure(failure) = err else {
        panic!("expected VerificationFailure");
    };
    assert!(!failure.report.checks_passed);
    assert!(failure.report.summary.contains("Jenkins build #9"));

    // 4) LeaseLost from transport -> cancelled_outcome
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Err(DeliveryError::LeaseLost)));
    let mut st = nj.take_store();
    let err = nj.run_loop(&job, &binding, &mut st, &stop, 100.0).unwrap_err();
    nj.store = st;
    let NativeRunError::Failure(failure) = err else {
        panic!("expected Failure on LeaseLost");
    };
    assert_eq!(failure.report.code, "verification_timeout_or_cancelled");

    // 5) Transport publication error -> cancel_wait + verification_process_unavailable
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Err(DeliveryError::Publication(
            PublicationError::new("transport_down"),
        ))));
    let mut st = nj.take_store();
    let err = nj.run_loop(&job, &binding, &mut st, &stop, 100.0).unwrap_err();
    nj.store = st;
    let NativeRunError::Failure(failure) = err else {
        panic!("expected Failure on transport error");
    };
    assert_eq!(failure.report.code, "verification_process_unavailable");

    // 6) Deadline exceeded -> cancelled_outcome without calling observe
    let obs_before = transport.observe_count.load(Ordering::SeqCst);
    let mut st = nj.take_store();
    let err = nj.run_loop(&job, &binding, &mut st, &stop, 5.0).unwrap_err();
    nj.store = st;
    assert_eq!(transport.observe_count.load(Ordering::SeqCst), obs_before);
    assert!(matches!(err, NativeRunError::Failure(_)));

    // 7) Stop flag set -> cancelled_outcome immediately
    let stop_now = AtomicBool::new(true);
    let mut st = nj.take_store();
    let err = nj.run_loop(&job, &binding, &mut st, &stop_now, 100.0).unwrap_err();
    nj.store = st;
    assert!(matches!(err, NativeRunError::Failure(_)));

    // 8) Lease lost during require_lease callback inside observe
    store
        .state
        .lock()
        .unwrap()
        .renew_replies
        .extend([Ok(true), Ok(false)]);
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::ObserveInvokeLease(Ok(passed_result)));
    let mut st = nj.take_store();
    let err = nj.run_loop(&job, &binding, &mut st, &stop, 100.0).unwrap_err();
    nj.store = st;
    assert!(matches!(err, NativeRunError::Failure(_)));

    // 9) EVENT_PROFILE branch vs main summaries + retry_observation
    for (branch_scope, expected_summary) in [
        (
            "detached",
            "Jenkins completed branch in-memory checks; browser/database were not run.",
        ),
        (
            "main",
            "Jenkins completed full main browser and four-suite backend checks.",
        ),
    ] {
        let sub = root.join(branch_scope);
        std::fs::create_dir_all(&sub).unwrap();
        let (mut nj_ev, _st_ev, _ex_ev, tr_ev) = build_harness(&sub, EVENT_PROFILE, &head, &tree);
        let plan = nj_ev.contract.plan(branch_scope).unwrap();
        nj_ev.config.checks = plan.checks.clone();
        nj_ev.config.required_hosted_checks = plan.required_hosted_checks();
        let binding_ev = make_binding(&nj_ev, &head, &tree, &base, branch_scope);
        let adir = nj_ev.directory(ACTION_ID).unwrap();
        std::fs::create_dir_all(&adir).unwrap();
        durable_json(&adir.join("native-binding.json"), &binding_ev, 0o600).unwrap();
        let checks_val = json!(passing_checks_json(&plan.checks));
        let stage_ev = crate::publication::ci_phases::event_stage_evidence_for_profile(
            EVENT_PROFILE,
            branch_scope,
            &checks_val,
            None,
        )
        .unwrap();
        tr_ev.steps.lock().unwrap().push_back(TransportStep::Observe(Ok(json!({
            "status": "passed",
            "summary": "green",
            "receipt": {
                "verification_profile": EVENT_PROFILE,
                "result_version": plan.result_version(),
                "coverage": plan.coverage(),
                "build_number": 21,
                "cleanup_confirmed": true,
                "check_receipt_sha256": "a".repeat(64),
                "checks": checks_val,
                "failure_kind": stage_ev["failure_kind"],
                "passed_kinds": stage_ev["passed_kinds"],
                "phase_results": stage_ev["phase_results"],
            }
        }))));
        let mut st = nj_ev.take_store();
        let report = nj_ev
            .run_loop(&job, &binding_ev, &mut st, &stop, 999_999_999.0)
            .unwrap();
        nj_ev.store = st;
        assert!(report.checks_passed);
        assert_eq!(report.summary, expected_summary);
        assert!(report.retry_observation.is_some());
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn prepare_run_native_evidence_binding_and_bundle_verification_work_end_to_end() {
    let root = std::env::temp_dir().join(format!("q17-nj-prepare-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let base = "c".repeat(40);

    let (mut nj, _store, exec, transport) = build_harness(&root, LEGACY_PROFILE, &head, &tree);
    nj.config.native_delivery_mode = "branch-first-v1".into();
    let job = make_job(&nj, &head, &base);

    // Full run_native in branch-first-v1 mode: publishes source, prepares binding + bundle, runs loop
    transport.steps.lock().unwrap().push_back(TransportStep::Observe(Ok(json!({
        "status": "passed",
        "summary": "all green",
        "receipt": {
            "build_number": 5,
            "cleanup_confirmed": true,
            "checks": passing_checks_json(&nj.config.checks),
        }
    }))));
    let stop = AtomicBool::new(false);
    let report = nj.run_native(&job, &root, &stop).unwrap();
    assert!(report.checks_passed);

    // Replay prepare returns identical binding
    let binding = nj.prepare(&job, &root).unwrap();
    let action_id = binding["request"]["action_id"].as_str().unwrap().to_string();
    let prepare_id = binding["request"]["prepare_action_id"].as_str().unwrap().to_string();

    // evidence_binding succeeds on matching index & source
    let ev_binding = nj.evidence_binding(&job, &root).unwrap();
    assert_eq!(ev_binding, binding);

    // evidence_binding rejects mismatched review_id
    let mut bad_job = job.clone();
    bad_job["gate_manifest_sha256"] = json!(format!("sha256:{}", "0".repeat(64)));
    assert_eq!(
        nj.evidence_binding(&bad_job, &root).unwrap_err().code(),
        "native_ci_gate_changed"
    );

    // Re-preparing with existing bundle (after removing native-binding.json) verifies list-heads
    let action_dir = nj.directory(&action_id).unwrap();
    std::fs::remove_file(action_dir.join("native-binding.json")).unwrap();
    let ref_name = format!("refs/forge/native-ci/{action_id}");
    exec.state.lock().unwrap().bundle_heads = Some(format!(
        "{head} {ref_name}\n{base} {ref_name}-main\n"
    ));
    let re_prepared = nj.prepare(&job, &root).unwrap();
    assert_eq!(re_prepared, binding);

    // Mismatched bundle heads rejected with native_ci_bundle_changed
    std::fs::remove_file(action_dir.join("native-binding.json")).unwrap();
    exec.state.lock().unwrap().bundle_heads = Some(format!("{} {ref_name}\n", "9".repeat(40)));
    assert_eq!(
        nj.prepare(&job, &root).unwrap_err().code(),
        "native_ci_bundle_changed"
    );
    // Restore binding, then mark cancel-intent.json -> prepare rejects with native_ci_action_cancelled
    durable_json(&action_dir.join("native-binding.json"), &binding, 0o600).unwrap();
    let _ = nj.directory(&prepare_id).unwrap();
    durable_json(&action_dir.join("cancel-intent.json"), &json!({"version": nj.version}), 0o600)
        .unwrap();
    assert_eq!(
        nj.prepare(&job, &root).unwrap_err().code(),
        "native_ci_action_cancelled"
    );

    // cancel_once rejects mutated cancel-intent.json
    assert_eq!(
        nj.cancel_once(&binding).unwrap_err().code(),
        "native_ci_cancellation_changed"
    );

    // cancel_wait retries until deadline and returns false when cancel keeps failing
    std::fs::remove_file(action_dir.join("cancel-intent.json")).unwrap();
    let ticks = Arc::new(Mutex::new(0.0_f64));
    let ticks_c = ticks.clone();
    nj.set_clock(Box::new(move || {
        let mut t = ticks_c.lock().unwrap();
        *t += 30.0;
        *t
    }));
    nj.cleanup_timeout = 50.0;
    transport.steps.lock().unwrap().extend([
        TransportStep::Cancel(Err(DeliveryError::Publication(PublicationError::new("retry")))),
        TransportStep::Cancel(Err(DeliveryError::Publication(PublicationError::new("retry")))),
    ]);
    assert!(!nj.cancel_wait(&binding));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn observe_native_saved_action_pr_validation_and_logical_gates_cover_all_paths() {
    let root = std::env::temp_dir().join(format!("q17-nj-observe-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let base = "c".repeat(40);

    let (mut nj, store, exec, transport) = build_harness(&root, LEGACY_PROFILE, &head, &tree);
    let job = make_job(&nj, &head, &base);
    let mut binding = nj.prepare(&job, &root).unwrap();
    let action_id = binding["request"]["action_id"].as_str().unwrap().to_string();
    let action_dir = nj.directory(&action_id).unwrap();

    // pr() without client fails closed
    assert_eq!(
        nj.pr(&job).unwrap_err().code(),
        "native_ci_pull_request_provider_unavailable"
    );

    // Install PR client and test invalid PR URLs, bad target_publication_id, closed/merged PRs
    nj.client = Some(GitHubPullRequestClient::new(
        nj.config.clone(),
        Box::new(exec.clone()),
    ));
    let mut bad_url = job.clone();
    bad_url["pr_url"] = json!("https://github.com/fixture/project/pull/042");
    assert_eq!(nj.pr(&bad_url).unwrap_err().code(), "native_ci_pull_request_changed");
    bad_url["pr_url"] = json!("https://github.com/other/repo/pull/42");
    assert_eq!(nj.pr(&bad_url).unwrap_err().code(), "native_ci_pull_request_changed");
    let mut bad_pub = job.clone();
    bad_pub["target_publication_id"] = json!("not-a-uuid");
    assert_eq!(nj.pr(&bad_pub).unwrap_err().code(), "native_ci_pull_request_changed");

    let branch = branch_name(&job, None).unwrap();
    let mut closed_pr = open_pr_payload(&nj, &job, &head, &branch);
    closed_pr["state"] = json!("closed");
    exec.state.lock().unwrap().pr_response = Some(closed_pr);
    assert_eq!(nj.pr(&job).unwrap_err().code(), "native_ci_pull_request_changed");

    let mut merged_pr = open_pr_payload(&nj, &job, &head, &branch);
    merged_pr["merged_at"] = json!("2026-01-01T00:00:00Z");
    exec.state.lock().unwrap().pr_response = Some(merged_pr);
    assert_eq!(nj.pr(&job).unwrap_err().code(), "native_ci_pull_request_changed");

    // Valid open PR
    exec.state.lock().unwrap().pr_response = Some(open_pr_payload(&nj, &job, &head, &branch));
    nj.pr(&job).unwrap();

    // observe_saved_action requires jenkins.json
    assert_eq!(
        nj.observe_saved_action(&job, &binding).unwrap_err().code(),
        "native_ci_submission_journal_required"
    );
    durable_json(&action_dir.join("jenkins.json"), &json!({"post_started": true}), 0o600).unwrap();

    // self_current rejects candidate_commit drift
    store.state.lock().unwrap().candidate_override = Some("9".repeat(40));
    let mut st = nj.take_store();
    assert_eq!(
        self_current(&mut st, &binding).unwrap_err().code(),
        "native_ci_candidate_changed"
    );
    nj.store = st;
    store.state.lock().unwrap().candidate_override = None;

    // Inactive source during observe cancels and returns native_ci_source_inactive
    store.state.lock().unwrap().active = false;
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::ObserveInvokeLease(Ok(json!({"status": "pending", "receipt": {}}))));
    assert_eq!(
        nj.observe_saved_action(&job, &binding).unwrap_err().code(),
        "native_ci_source_inactive"
    );
    store.state.lock().unwrap().active = true;

    // Non-object receipt -> native_ci_check_accounting_invalid
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(json!({"status": "passed", "receipt": "bad"}))));
    assert_eq!(
        nj.observe_saved_action(&job, &binding).unwrap_err().code(),
        "native_ci_check_accounting_invalid"
    );

    // Pending status produces pending checks
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(json!({
            "status": "pending",
            "summary": "running",
            "receipt": {"queue_id": 11, "build_number": 12}
        }))));
    let pending = nj.observe_saved_action(&job, &binding).unwrap();
    assert_eq!(pending.status, "pending");
    assert!(pending.findings.is_empty());
    assert!(pending.checks.iter().all(|c| c["status"] == "pending"));

    // Unclean passed -> native_ci_check_accounting_invalid; unclean failed -> native_ci_scope_unstopped
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(json!({
            "status": "passed",
            "summary": "ok",
            "receipt": {
                "build_number": 12,
                "cleanup_confirmed": false,
                "checks": passing_checks_json(&nj.config.checks),
            }
        }))));
    assert_eq!(
        nj.observe_saved_action(&job, &binding).unwrap_err().code(),
        "native_ci_check_accounting_invalid"
    );
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(json!({
            "status": "failed",
            "summary": "unclean fail",
            "receipt": {
                "build_number": 12,
                "cleanup_confirmed": false,
                "checks": [{"index": 0, "argv": nj.config.checks[0], "returncode": 1}],
            }
        }))));
    assert_eq!(
        nj.observe_saved_action(&job, &binding).unwrap_err().code(),
        "native_ci_scope_unstopped"
    );

    // Failed report with all checks green -> native_ci_failure_outside_fixed_checks
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(json!({
            "status": "failed",
            "summary": "outer fail",
            "receipt": {
                "build_number": 12,
                "cleanup_confirmed": true,
                "checks": passing_checks_json(&nj.config.checks),
            }
        }))));
    assert_eq!(
        nj.observe_saved_action(&job, &binding).unwrap_err().code(),
        "native_ci_failure_outside_fixed_checks"
    );

    // Failed report with a failing check -> maps finding check_id to logical check
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(json!({
            "status": "failed",
            "summary": "check 0 failed",
            "receipt": {
                "build_number": 12,
                "queue_id": 11,
                "cleanup_confirmed": true,
                "checks": [{"index": 0, "argv": nj.config.checks[0], "returncode": 2}],
            }
        }))));
    let failed_hosted = nj.observe_saved_action(&job, &binding).unwrap();
    assert_eq!(failed_hosted.status, "failed");
    assert_eq!(failed_hosted.checks[0]["status"], "failure");
    assert!(!failed_hosted.findings.is_empty());

    // Full observe_native path: write reviewed candidate manifest and verify pass + drift checks
    let gate_source = gate_source_digest(&BTreeMap::new(), &nj.contract.profile);
    let manifest = json!({
        "review_id": REVIEW_ID,
        "task_id": TASK_ID,
        "attempt_id": ATTEMPT_ID,
        "workspace_digest": "f".repeat(64),
        "candidate_commit": head,
        "integration_base": base,
        "gate_source_sha256": gate_source,
        "gate_manifest_sha256": job["gate_manifest_sha256"],
        "checks_passed": true,
        "native_ci": binding,
    });
    let review_dir = nj.candidates.directory(REVIEW_ID).unwrap();
    std::fs::create_dir_all(review_dir.join("repository")).unwrap();
    nj.candidates.record(&json!({"review_id": REVIEW_ID}), &manifest).unwrap();
    transport
        .steps
        .lock()
        .unwrap()
        .push_back(TransportStep::Observe(Ok(json!({
            "status": "passed",
            "summary": "green",
            "receipt": {
                "build_number": 14,
                "queue_id": 11,
                "cleanup_confirmed": true,
                "checks": passing_checks_json(&nj.config.checks),
            }
        }))));
    let hosted_ok = nj.observe_native(&job).unwrap();
    assert_eq!(hosted_ok.status, "passed");
    assert!(hosted_ok.checks.iter().all(|c| c["status"] == "success"));

    // Mutated candidate_commit in manifest triggers native_ci_candidate_changed
    let mut bad_manifest = manifest.clone();
    bad_manifest["checks_passed"] = json!(false);
    let _ = std::fs::remove_file(review_dir.join("review.json"));
    nj.candidates
        .record(&json!({"review_id": REVIEW_ID}), &bad_manifest)
        .unwrap();
    assert_eq!(
        nj.observe_native(&job).unwrap_err().code(),
        "native_ci_candidate_changed"
    );

    // EVENT_PROFILE logical phase aggregation (success, failure, skipped)
    let sub = root.join("ev-observe");
    std::fs::create_dir_all(&sub).unwrap();
    let (mut nj_ev, _st_ev, ex_ev, tr_ev) = build_harness(&sub, EVENT_PROFILE, &head, &tree);
    let plan = nj_ev.contract.plan("detached").unwrap();
    nj_ev.config.checks = plan.checks.clone();
    nj_ev.config.required_hosted_checks = plan.required_hosted_checks();
    nj_ev.client = Some(GitHubPullRequestClient::new(
        nj_ev.config.clone(),
        Box::new(ex_ev.clone()),
    ));
    let ev_job = make_job(&nj_ev, &head, &base);
    let ev_branch = branch_name(&ev_job, None).unwrap();
    ex_ev.state.lock().unwrap().pr_response = Some(open_pr_payload(&nj_ev, &ev_job, &head, &ev_branch));
    binding = make_binding(&nj_ev, &head, &tree, &base, "detached");
    let adir = nj_ev.directory(ACTION_ID).unwrap();
    std::fs::create_dir_all(&adir).unwrap();
    durable_json(&adir.join("native-binding.json"), &binding, 0o600).unwrap();
    durable_json(&adir.join("jenkins.json"), &json!({"post_started": true}), 0o600).unwrap();
    let ev_checks_val = json!([{"index": 0, "argv": plan.checks[0], "returncode": 1}]);
    let ev_stage = crate::publication::ci_phases::event_stage_evidence_for_profile(
        EVENT_PROFILE,
        "detached",
        &ev_checks_val,
        Some("verification_failed"),
    )
    .unwrap();
    tr_ev.steps.lock().unwrap().push_back(TransportStep::Observe(Ok(json!({
        "status": "failed",
        "summary": "phase 0 failed",
        "receipt": {
            "verification_profile": EVENT_PROFILE,
            "result_version": plan.result_version(),
            "coverage": plan.coverage(),
            "build_number": 33,
            "queue_id": 44,
            "cleanup_confirmed": true,
            "failure": "verification_failed",
            "check_receipt_sha256": "a".repeat(64),
            "checks": ev_checks_val,
            "failure_kind": ev_stage["failure_kind"],
            "passed_kinds": ev_stage["passed_kinds"],
            "phase_results": ev_stage["phase_results"],
        }
    }))));
    let ev_res = nj_ev.observe_saved_action(&ev_job, &binding).unwrap();
    assert_eq!(ev_res.status, "failed");
    assert!(ev_res.checks.iter().any(|c| c["status"] == "failure"));
    assert!(ev_res.checks.iter().any(|c| c["status"] == "skipped"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reconciliation_batch_skips_terminal_cancels_active_and_suppresses_warnings() {
    let root = std::env::temp_dir().join(format!("q17-nj-reconcile-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let base = "c".repeat(40);

    let (mut nj, store, _exec, transport) = build_harness(&root, LEGACY_PROFILE, &head, &tree);
    let now = Arc::new(Mutex::new(100.0_f64));
    let now_c = now.clone();
    nj.set_clock(Box::new(move || *now_c.lock().unwrap()));

    // Missing actions dir is Ok(())
    nj.reconcile_once(1).unwrap();

    let actions_dir = nj.delivery.config.state_root.join("actions");
    std::fs::create_dir_all(&actions_dir).unwrap();
    assert_eq!(
        nj.reconcile_once(0).unwrap_err().code(),
        "Invalid native CI reconciliation batch"
    );
    assert_eq!(
        nj.reconcile_once(129).unwrap_err().code(),
        "Invalid native CI reconciliation batch"
    );

    // Create: (a) non-dir file, (b) symlink dir, (c) empty dir without binding,
    // (d) already cancelled dir, (e) already observed passed dir, (f) inactive dir requiring cancel,
    // (g) corrupt dir triggering reconciliation_warning.
    std::fs::write(actions_dir.join("00-plain-file"), b"x").unwrap();
    let symlink_target = root.join("symlink-target");
    std::fs::create_dir_all(&symlink_target).unwrap();
    symlink(&symlink_target, actions_dir.join("01-symlink")).unwrap();
    std::fs::create_dir_all(actions_dir.join("02-no-binding")).unwrap();

    let aid_cancelled = "10000000-0000-4000-8000-000000000011";
    let aid_observed = "10000000-0000-4000-8000-000000000012";
    let aid_needs_cancel = "10000000-0000-4000-8000-000000000013";
    let aid_corrupt = "10000000-0000-4000-8000-000000000014";

    for (aid, setup_kind) in [
        (aid_cancelled, "cancelled"),
        (aid_observed, "observed"),
        (aid_needs_cancel, "needs_cancel"),
        (aid_corrupt, "corrupt"),
    ] {
        let dir = actions_dir.join(aid);
        std::fs::create_dir_all(&dir).unwrap();
        let mut b = make_binding(&nj, &head, &tree, &base, "detached");
        b["request"]["action_id"] = json!(aid);
        match setup_kind {
            "cancelled" => {
                durable_json(&dir.join("native-binding.json"), &b, 0o600).unwrap();
                durable_json(
                    &dir.join("cancel-observation.json"),
                    &json!({"status": "cancelled", "receipt": {"cleanup_confirmed": true}}),
                    0o600,
                )
                .unwrap();
            }
            "observed" => {
                durable_json(&dir.join("native-binding.json"), &b, 0o600).unwrap();
                durable_json(
                    &dir.join("observation.json"),
                    &json!({"status": "passed", "receipt": {"cleanup_confirmed": true}}),
                    0o600,
                )
                .unwrap();
            }
            "needs_cancel" => {
                durable_json(&dir.join("native-binding.json"), &b, 0o600).unwrap();
            }
            "corrupt" => {
                durable_json(&dir.join("native-binding.json"), &json!({"version": "bad"}), 0o600)
                    .unwrap();
            }
            _ => unreachable!(),
        }
    }

    store.state.lock().unwrap().active = false;
    // Paginate through all entries with limit=2
    for _ in 0..5 {
        nj.reconcile_once(2).unwrap();
    }
    assert_eq!(transport.cancel_count.load(Ordering::SeqCst), 1);
    assert!(nj.reconciliation_warnings.contains_key(aid_corrupt));

    // Warning sanitization, suppression within 60s, reset after 60s, and 128-entry eviction
    nj.reconciliation_warning(Path::new("/tmp/not-a-uuid"), "BAD CODE!", "123Invalid");
    assert_eq!(
        nj.reconciliation_warnings["unavailable"].0,
        ("observation_unavailable".to_string(), "Exception".to_string())
    );
    nj.reconciliation_warning(Path::new("/tmp/not-a-uuid"), "BAD CODE!", "123Invalid");
    assert_eq!(nj.reconciliation_warnings["unavailable"].2, 1);
    *now.lock().unwrap() = 200.0;
    nj.reconciliation_warning(Path::new("/tmp/not-a-uuid"), "BAD CODE!", "123Invalid");
    assert_eq!(nj.reconciliation_warnings["unavailable"].2, 0);

    for i in 0..135_u32 {
        let u = Uuid::from_u128(0x2000_0000_0000_4000_8000_0000_0000_0000 + u128::from(i));
        nj.reconciliation_warning(&actions_dir.join(u.to_string()), "good_code", "GoodErr");
    }
    assert!(nj.reconciliation_warnings.len() <= 128);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn persistent_branch_publish_source_publication_job_and_files_parser_cover_all_branches() {
    let root = std::env::temp_dir().join(format!("q17-nj-publish-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let base = "c".repeat(40);

    let (mut nj, store, exec, _transport) = build_harness(&root, LEGACY_PROFILE, &head, &tree);
    let job = make_job(&nj, &head, &base);
    let branch_prov = RecordingBranchProvider::persistent("feature/codex", "codex-primary");
    nj.branch_provider = Some(Box::new(branch_prov.clone()));

    // Acquire conflict & store error propagate cleanly
    let mut conflict = BranchOwnershipConflictError::new("busy");
    conflict.code = "branch_reserved_elsewhere".into();
    branch_prov.state.lock().unwrap().acquire_result = Err(BranchError::Conflict(Box::new(conflict)));
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "branch_reserved_elsewhere"
    );
    branch_prov.state.lock().unwrap().acquire_result = Err(BranchError::Store("db_down".into()));
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "db_down"
    );

    // Valid persistent v2 publish_source
    branch_prov.state.lock().unwrap().acquire_result =
        Ok(Some(make_reservation("feature/codex", "codex-primary", Some(base.clone()))));
    exec.state.lock().unwrap().remote_head = Some(base.clone());
    let published = nj.publish_source(&job, &root, None).unwrap();
    assert_eq!(published["version"], "forge-native-branch-v2");
    assert_eq!(published["event_id"], AGENT_EVENT_ID);
    assert_eq!(published["branch"], "feature/codex");

    // Replay with matching receipt and remote head == candidate succeeds
    let replayed = nj.publish_source(&job, &root, None).unwrap();
    assert_eq!(replayed, published);

    // Mutated event.json triggers native_branch_event_changed
    let receipt_path = nj
        .delivery
        .config
        .state_root
        .join("branches")
        .join(format!("{REVIEW_ID}.json"));
    durable_json(
        &receipt_path.with_extension("event.json"),
        &json!({"event_id": EVENT_ID, "correlation_id": CORR_ID}),
        0o600,
    )
    .unwrap();
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "native_branch_event_changed"
    );
    let _ = std::fs::remove_file(receipt_path.with_extension("event.json"));

    // Invalid event response from store triggers native_branch_event_unconfirmed
    store.state.lock().unwrap().agent_branch_event = json!({"event_id": "bad"});
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "native_branch_event_unconfirmed"
    );
    store.state.lock().unwrap().agent_branch_event =
        json!({"event_id": AGENT_EVENT_ID, "correlation_id": CORR_ID});

    // Existing receipt but remote reverted to base triggers native_branch_requires_reconcile
    exec.state.lock().unwrap().remote_head = Some(base.clone());
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "native_branch_requires_reconcile"
    );

    // Unexpected remote head not in allowed list triggers native_branch_identity_changed
    exec.state.lock().unwrap().remote_head = Some("9".repeat(40));
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "native_branch_identity_changed"
    );

    // Fresh publish where push fails with non-matching remote -> native_branch_requires_reconcile
    std::fs::remove_file(&receipt_path).unwrap();
    exec.state.lock().unwrap().remote_head = Some(base.clone());
    exec.state.lock().unwrap().push_fail = true;
    exec.state.lock().unwrap().push_sets_remote_even_on_fail = false;
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "native_branch_requires_reconcile"
    );

    // Push fails AFTER remote actually updated -> succeeds on reconciliation check
    std::fs::remove_file(&receipt_path).unwrap();
    exec.state.lock().unwrap().remote_head = Some(base.clone());
    exec.state.lock().unwrap().push_sets_remote_even_on_fail = true;
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap()["event_id"],
        AGENT_EVENT_ID
    );
    exec.state.lock().unwrap().push_fail = false;

    // Remote already matches head without existing receipt -> native_branch_identity_changed
    std::fs::remove_file(&receipt_path).unwrap();
    exec.state.lock().unwrap().remote_head = Some(head.clone());
    assert_eq!(
        nj.publish_source(&job, &root, None).unwrap_err().code(),
        "native_branch_identity_changed"
    );

    // publication_job: no native_ci, v1, v2, and identity mismatch
    let review_dir = nj.candidates.directory(REVIEW_ID).unwrap();
    std::fs::create_dir_all(&review_dir).unwrap();
    nj.candidates
        .record(&json!({"review_id": REVIEW_ID}), &json!({"review_id": REVIEW_ID}))
        .unwrap();
    assert_eq!(nj.publication_job(&job).unwrap(), job);

    let mut binding = make_binding(&nj, &head, &tree, &base, "detached");
    binding["source_publication"] = json!({
        "version": "forge-native-branch-v2",
        "scope": binding["scope"],
        "candidate_commit": head,
        "branch_publication_id": REVIEW_ID,
        "branch": "feature/codex",
        "agent_profile": "codex-primary",
        "reservation_epoch": 3,
    });
    let action_dir = nj.directory(ACTION_ID).unwrap();
    std::fs::create_dir_all(&action_dir).unwrap();
    durable_json(&action_dir.join("native-binding.json"), &binding, 0o600).unwrap();
    let _ = std::fs::remove_file(review_dir.join("review.json"));
    nj.candidates
        .record(
            &json!({"review_id": REVIEW_ID}),
            &json!({
                "review_id": REVIEW_ID,
                "task_id": TASK_ID,
                "candidate_commit": head,
                "native_ci": binding,
            }),
        )
        .unwrap();
    let v2_job = nj.publication_job(&job).unwrap();
    assert_eq!(v2_job["branch_name"], "feature/codex");
    assert_eq!(v2_job["agent_profile"], "codex-primary");

    // v1 source_publication
    let v1_branch = branch_name(&job, None).unwrap();
    binding["source_publication"] = json!({
        "version": "forge-native-branch-v1",
        "scope": binding["scope"],
        "candidate_commit": head,
        "branch_publication_id": REVIEW_ID,
        "branch": v1_branch,
    });
    durable_json(&action_dir.join("native-binding.json"), &binding, 0o600).unwrap();
    let _ = std::fs::remove_file(review_dir.join("review.json"));
    nj.candidates
        .record(
            &json!({"review_id": REVIEW_ID}),
            &json!({
                "review_id": REVIEW_ID,
                "task_id": TASK_ID,
                "candidate_commit": head,
                "native_ci": binding,
            }),
        )
        .unwrap();
    let v1_job = nj.publication_job(&job).unwrap();
    assert_eq!(v1_job["branch_publication_id"], REVIEW_ID);

    // v1 branch mismatch -> native_branch_identity_changed
    binding["source_publication"]["branch"] = json!("wrong-branch");
    durable_json(&action_dir.join("native-binding.json"), &binding, 0o600).unwrap();
    let _ = std::fs::remove_file(review_dir.join("review.json"));
    nj.candidates
        .record(
            &json!({"review_id": REVIEW_ID}),
            &json!({
                "review_id": REVIEW_ID,
                "task_id": TASK_ID,
                "candidate_commit": head,
                "native_ci": binding,
            }),
        )
        .unwrap();
    assert_eq!(
        nj.publication_job(&job).unwrap_err().code(),
        "native_branch_identity_changed"
    );

    // files() parsing valid & invalid ls-tree entries
    exec.state.lock().unwrap().ls_tree_raw = format!(
        "100644 blob {}\ta/b.rs\0100755 blob {}\tscripts/run.sh\0",
        "1".repeat(40),
        "2".repeat(40)
    )
    .into_bytes();
    let parsed = nj.files(&root, &head).unwrap();
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed["a/b.rs"], json!(["100644", "1".repeat(40)]));

    for bad in [
        b"no-tab-line\0".as_slice(),
        b"100644 blob\ta.rs\0".as_slice(),
        format!("120000 blob {}\tlink\0", "1".repeat(40)).as_bytes().to_vec().leak(),
        format!("100644 tree {}\tdir\0", "1".repeat(40)).as_bytes().to_vec().leak(),
        format!("100644 blob {}\t/abs.rs\0", "1".repeat(40)).as_bytes().to_vec().leak(),
        format!("100644 blob {}\ta/../b.rs\0", "1".repeat(40)).as_bytes().to_vec().leak(),
        format!("100644 blob {}\tbad\x01.rs\0", "1".repeat(40)).as_bytes().to_vec().leak(),
    ] {
        exec.state.lock().unwrap().ls_tree_raw = bad.to_vec();
        assert_eq!(
            nj.files(&root, &head).unwrap_err().code(),
            "native_ci_source_unsupported"
        );
    }

    // to_publication covers all 3 ProviderError variants
    assert_eq!(
        to_publication(ProviderError::Publication(PublicationError::new("p_err"))).code(),
        "p_err"
    );
    assert_eq!(
        to_publication(ProviderError::Other("other_err".into())).code(),
        "other_err"
    );
    let rejected = SourceArtifactRejected {
        code: "source_artifact_rejected".into(),
        candidate_commit: head.clone(),
        candidate_tree: tree.clone(),
        prepared_tree: tree.clone(),
        rejections: vec![("x".into(), "symlink".into())],
        rejected_count: 1,
    };
    assert_eq!(
        to_publication(ProviderError::SourceArtifacts(Box::new(rejected.clone()))).code(),
        rejected.code
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn spool_historical_terminal_stage_evidence_and_factory_validation_cover_contracts() {
    let root = std::env::temp_dir().join(format!("q17-nj-spool-fac-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let head = "a".repeat(40);
    let tree = "b".repeat(40);
    let base = "c".repeat(40);

    let (mut nj, store, exec, _transport) = build_harness(&root, LEGACY_PROFILE, &head, &tree);

    // install_identities: content-v2 requires provider
    nj.config.native_identity_protocol = "content-v2".into();
    assert!(nj.install_identities(None).is_err());
    nj.config.native_identity_protocol = "legacy-v1".into();
    assert!(nj.install_identities(None).is_ok());

    // Build a real native_action_id binding for historical_terminal + spool checks
    let scope = json!({
        "owner_id": "fixture-owner",
        "project_alias": "homelab",
        "task_id": TASK_ID,
        "attempt_id": ATTEMPT_ID,
        "review_id": REVIEW_ID,
        "workflow_id": WORKFLOW_ID,
        "correlation_id": CORR_ID,
    });
    let native_gate = "d".repeat(64);
    let mut ident = scope.clone();
    ident["candidate_commit"] = json!(head);
    ident["candidate_tree"] = json!(tree);
    ident["native_gate_manifest_sha256"] = json!(native_gate);
    let real_action = native_action_id(&nj.version, &ident).unwrap();
    let prepare_id = Uuid::new_v5(&Uuid::parse_str(&real_action).unwrap(), b"candidate-bundle")
        .to_string();

    let mut binding = make_binding(&nj, &head, &tree, &base, "detached");
    binding["request"]["action_id"] = json!(real_action);
    binding["request"]["prepare_action_id"] = json!(prepare_id);
    binding["transport_sha256"] = json!("9".repeat(64)); // retired transport != current
    let scope_map: Map<String, Value> = binding["scope"].as_object().unwrap().clone();
    let action_dir = nj.directory(&real_action).unwrap();
    std::fs::create_dir_all(&action_dir).unwrap();
    durable_json(&action_dir.join("native-binding.json"), &binding, 0o600).unwrap();

    // Matching spool request.json
    let mut expected_req = nj
        .expected_spool_request(&binding, &scope_map, &real_action)
        .unwrap();
    expected_req.insert("bundle_sha256".into(), json!("e".repeat(64)));
    let spool_dir = nj.delivery.config.spool_root.join(&real_action);
    std::fs::create_dir_all(&spool_dir).unwrap();
    durable_json(&spool_dir.join("request.json"), &Value::Object(expected_req), 0o600).unwrap();
    assert!(nj.spool_request_matches(&binding, &scope_map, &real_action));

    // historical_terminal with historical_no_process succeeds when inactive
    store.state.lock().unwrap().active = false;
    store.state.lock().unwrap().state_name = "cancelled".into();
    durable_json(
        &action_dir.join("cancel-intent.json"),
        &json!({"version": binding["version"], "action_id": real_action, "scope": binding["scope"]}),
        0o600,
    )
    .unwrap();
    durable_json(
        &action_dir.join("cancel-observation.json"),
        &json!({
            "status": "cancelled",
            "receipt": {
                "provider": "jenkins",
                "target_action_id": real_action,
                "process_started": false,
            }
        }),
        0o600,
    )
    .unwrap();
    durable_json(&action_dir.join("observation.json"), &json!({"status": "pending"}), 0o600)
        .unwrap();
    assert!(nj.historical_terminal(&action_dir));

    // Adding jenkins.json invalidates historical_no_process and falls through to root results check
    durable_json(&action_dir.join("jenkins.json"), &json!({"post_started": true}), 0o600).unwrap();
    assert!(!nj.historical_no_process(&action_dir, &binding, &scope_map));
    durable_json(
        &action_dir.join("observation.json"),
        &json!({
            "status": "passed",
            "receipt": {
                "cleanup_confirmed": true,
                "check_receipt_sha256": "0".repeat(64),
            }
        }),
        0o600,
    )
    .unwrap();
    // Root result file does not exist -> historical_terminal returns false
    assert!(!nj.historical_terminal(&action_dir));

    // stage_evidence::persist_stage_artifacts: cache sync (hit_main_seed -> hit_main) + task_branch_scope fallback + stage recording
    let branch_prov = RecordingBranchProvider::persistent("feature/codex", "codex-primary");
    nj.branch_provider = Some(Box::new(branch_prov.clone()));
    store.state.lock().unwrap().task_scope = Some(json!({"agent_profile": "codex-primary"}));
    let receipt_body = json!({
        "build_number": 55,
        "cleanup_confirmed": true,
        "cache": {"restore_status": "hit_main_seed"},
        "checks": passing_checks_json(&nj.config.checks),
    });
    let mut st_box: Box<dyn NativeCiStorePort> = Box::new(store.clone());
    nj.persist_stage_artifacts(&binding, &json!({"status": "passed", "receipt": receipt_body}), st_box.as_mut());
    let syncs = branch_prov.state.lock().unwrap().cache_syncs.clone();
    assert_eq!(
        syncs,
        vec![(
            "homelab".to_string(),
            "codex-primary".to_string(),
            "feature/codex".to_string(),
            "hit_main".to_string(),
        )]
    );
    assert!(!store.state.lock().unwrap().stage_evidence_calls.is_empty());

    // Empty action & missing receipt are clean no-ops
    let calls_before = store.state.lock().unwrap().stage_evidence_calls.len();
    nj.persist_stage_artifacts(&json!({"request": {"action_id": ""}, "scope": scope}), &json!({"receipt": {}}), st_box.as_mut());
    nj.persist_stage_artifacts(&binding, &json!({"status": "passed"}), st_box.as_mut());
    assert_eq!(store.state.lock().unwrap().stage_evidence_calls.len(), calls_before);

    // create_native_jenkins factory: missing config, bad json, profile mismatch, scope mismatch, branch-first job mismatch, project mismatch, and happy path
    let deliv_path = root.join("delivery.json");
    let make_opts = || NativeJenkinsOptions {
        client: None,
        stop: Some(Arc::new(AtomicBool::new(false))),
        jenkins_instance: Some("primary".into()),
        identity_provider: None,
        branch_provider: None,
        execute: Box::new(exec.clone()),
        git_port: Arc::new(DummyGitPort),
    };
    let make_nj = |cfg: &crate::publication::publication_config::PublicationConfig| {
        create_native_jenkins(
            cfg,
            Box::new(store.clone()),
            GitRepositoryProvider::new(cfg.clone(), Box::new(exec.clone()), None, None),
            ReviewedCandidateProvider::new(
                cfg.state_root().join("reviews"),
                json!(cfg.checks),
                json!(cfg.required_hosted_checks),
                cfg.jenkins_verification_profile.clone(),
                BTreeMap::new(),
                Box::new(GitRepositoryProvider::new(
                    cfg.clone(),
                    Box::new(exec.clone()),
                    None,
                    None,
                )),
                None,
            ),
            Box::new(OkSup),
            make_opts(),
        )
    };
    let mut cfg = nj.config.clone();
    let legacy_plan = CiGateContractFactory::new(LEGACY_PROFILE)
        .unwrap()
        .create()
        .plan("detached")
        .unwrap();
    cfg.checks = legacy_plan.checks.clone();
    cfg.required_hosted_checks = legacy_plan.required_hosted_checks();
    cfg.jenkins_delivery_config = None;
    assert!(make_nj(&cfg).is_err());

    cfg.jenkins_delivery_config = Some(deliv_path.clone());
    std::fs::write(&deliv_path, b"not-json").unwrap();
    std::fs::set_permissions(&deliv_path, PermissionsExt::from_mode(0o600)).unwrap();
    assert!(make_nj(&cfg).is_err());

    let mut deliv_json = json!({
        "owner": "fixture-owner",
        "worker_id": "worker-1",
        "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
        "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
        "state_root": root.join("deliv-state"),
        "spool_root": root.join("spool"),
        "results_root": root.join("results"),
        "github_config_dir": root.join("home/.config/gh"),
        "ci_service": {"endpoint": "http://127.0.0.1:8792", "token_file": root.join("ci.token")},
        "verifier": "/etc/hosts",
        "verification_profile": SCOPED_PROFILE,
    });
    durable_json(&deliv_path, &deliv_json, 0o600).unwrap();
    assert!(make_nj(&cfg).is_err()); // profile mismatch

    deliv_json["verification_profile"] = json!(LEGACY_PROFILE);
    deliv_json["jenkins_job"] = json!("wrong-job");
    durable_json(&deliv_path, &deliv_json, 0o600).unwrap();
    cfg.native_delivery_mode = "branch-first-v1".into();
    assert!(make_nj(&cfg).is_err()); // branch-first requires isolated job

    deliv_json["jenkins_job"] = json!("forge-native-candidate");
    deliv_json["projects"]["homelab"]["repository"] = json!("wrong/repo");
    durable_json(&deliv_path, &deliv_json, 0o600).unwrap();
    assert!(make_nj(&cfg).is_err()); // project scope changed

    deliv_json["projects"]["homelab"]["repository"] = json!("fixture/project");
    durable_json(&deliv_path, &deliv_json, 0o600).unwrap();
    let factory_err = make_nj(&cfg).err().expect("verifier parity check rejects /etc/hosts");
    assert!(
        factory_err.contains("verifier") || factory_err.contains("Python"),
        "expected factory to pass config/scope checks and reach verifier parity: {factory_err}"
    );

    // directory() rejects symlinked action directory & scope() rejects mismatched job field
    let bad_action = "10000000-0000-4000-8000-000000000099";
    let link_path = nj.delivery.config.state_root.join("actions").join(bad_action);
    std::fs::create_dir_all(link_path.parent().unwrap()).unwrap();
    symlink(&root, &link_path).unwrap();
    assert_eq!(nj.directory(bad_action).unwrap_err().code(), "native_ci_state_changed");
    let job = make_job(&nj, &head, &base);
    let mut wrong_job = job.clone();
    wrong_job["task_id"] = json!("99999999-9999-4999-8999-999999999999");
    assert_eq!(
        nj.scope(&scope, &wrong_job).unwrap_err().code(),
        "native_ci_scope_changed"
    );

    // SharedNativeCi trait delegations
    let mut shared = SharedNativeCi::new(nj);
    shared.set_drain(None);
    shared.reconcile_once(1).unwrap();
    ChecksPort::quiesce(&mut shared, &job).unwrap();
    assert!(NativeCiPort::prepare_identity(&mut shared, &job, &root).unwrap().is_none());
    assert!(NativeCiPort::evidence(&mut shared, &job, &root).unwrap().is_none());
    assert!(NativeCiPort::identity_reference(&mut shared, &json!({})).is_err());
    assert!(HostedChecksPort::observe(&mut shared, &job).is_err());
    assert!(MergeNativeCiPort::publication_job(&mut shared, &job).is_err());
    assert!(ChecksPort::run(&mut shared, &job, &root, &AtomicBool::new(true)).is_err());

    let _ = std::fs::remove_dir_all(&root);
}
