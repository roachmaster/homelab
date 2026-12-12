//! Public post-merge consumer tests. All Git and Jenkins requests use typed, closed fixtures.
use forge_work::publication::artifact_source::GitArtifactGitPort;
use forge_work::publication::ci_contract::{CiGateContractFactory, LEGACY_PROFILE, SCOPED_PROFILE};
use forge_work::publication::delivery_stores::{
    PostMergeStorePort, RequireLease, StageEvidencePort,
};
use forge_work::publication::durable_files::durable_json;
use forge_work::publication::post_merge::{
    verification_action_id, PostMergeProviderPort, PostMergeWorker, StageEvidenceContext,
};
use forge_work::publication::post_merge_provider::{
    PostMergeProviderFactory, PostMergeVerificationProvider,
};
use forge_work::publication::publication_clients::{
    CommandExecutor, ProviderError, PublicationError, PublicationResult,
};
use forge_work::publication::publication_config::{parse_config, PublicationConfig};
use forge_work::publication::trusted_delivery::{CiVerifierPort, DeliveryConfig, DeliveryResult};
use forge_work::publication::trusted_delivery_provider::TrustedDeliveryPort;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

const POST_MERGE: &str = "76000000-0000-4000-8000-000000000001";
const WORKFLOW: &str = "76000000-0000-4000-8000-000000000002";
const CORRELATION: &str = "76000000-0000-4000-8000-000000000003";
const LEASE: &str = "76000000-0000-4000-8000-000000000004";
const RETRY: &str = "76000000-0000-4000-8000-000000000005";
const COMMIT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TREE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ADVANCED: &str = "cccccccccccccccccccccccccccccccccccccccc";
const REMOTE: &str = "https://github.com/fixture/project.git";

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("forge-post-merge-flow-{}", Uuid::new_v4()));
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

fn config(root: &Path) -> PublicationConfig {
    let worker = forge_work::worker::config::parse_config(&json!({
        "worker_id": "fixture-worker", "owner": "fixture-owner",
        "database": {"host":"/run/postgresql","port":5432,"name":"forge_agent","user":"fixture"},
        "account": {"user":"fixture","uid":1000,"gid":1000,"home":root.join("home")},
        "workspace_root":root.join("workspaces"), "state_root":root.join("state"),
        "projects":{"homelab":root.join("repo")},
        "profiles":{"codex-primary":{"backend":"codex","model":"fixture","modes":["plan"]}},
        "binaries":{"codex":"/usr/bin/false"}, "autonomous_projects":["homelab"]
    }))
    .unwrap();
    parse_config(
        &json!({
            "worker_config":root.join("worker.json"), "repositories":{"homelab":"fixture/project"},
            "github_config_dir":root.join("home/.config/gh"), "merge_enabled":true, "hosted_provider":"jenkins",
            "jenkins_delivery_config":root.join("branch.json"), "post_merge_enabled":true,
            "post_merge_jenkins_delivery_config":root.join("main.json")
        }),
        &worker,
        None,
    )
    .unwrap()
}

fn job() -> Value {
    json!({
        "post_merge_id": POST_MERGE, "owner_id": "fixture-owner", "project_alias": "homelab",
        "workflow_id": WORKFLOW, "correlation_id": CORRELATION, "lease_token": LEASE,
        "merge_commit": COMMIT, "merge_tree": TREE, "request": null, "receipt": null,
    })
}

fn verification_request(job: &Value) -> Value {
    let action = verification_action_id(job).unwrap();
    let prepare = Uuid::new_v5(&action, b"prepare-v1");
    json!({
        "action_id": action.to_string(), "prepare_action_id": prepare.to_string(),
        "workflow_id": WORKFLOW, "project_alias": "homelab", "correlation_id": CORRELATION,
        "candidate_commit": COMMIT, "candidate_tree": TREE, "integration_base": COMMIT,
        "gate_manifest_sha256": format!("{SCOPED_PROFILE}:main"),
        "verification_profile": SCOPED_PROFILE, "source_branch": "main", "branch_scope": "main",
    })
}

#[derive(Default)]
struct Store {
    state: Mutex<StoreState>,
    start_allowed: bool,
    checkpoint_allowed: bool,
    renew_allowed: bool,
    retry_allowed: bool,
}

#[derive(Default)]
struct StoreState {
    pending: Option<Value>,
    claims: Vec<String>,
    checkpoints: Vec<Value>,
    checkpoint_rejections: usize,
    retries: Vec<Value>,
    finishes: Vec<(String, Value, String)>,
}

impl Store {
    fn admit() -> Self {
        Self {
            start_allowed: true,
            checkpoint_allowed: true,
            renew_allowed: true,
            retry_allowed: true,
            ..Self::default()
        }
    }

    fn submit(&self, job: Value) {
        self.state.lock().unwrap().pending = Some(job);
    }
}

impl PostMergeStorePort for Store {
    fn post_merge_claim(&self, worker_id: &str) -> Result<Option<Value>, ProviderError> {
        let mut state = self.state.lock().unwrap();
        state.claims.push(worker_id.to_string());
        Ok(state.pending.take())
    }

    fn post_merge_renew(&self, job: &Value) -> Result<bool, ProviderError> {
        assert_eq!(job["lease_token"], LEASE);
        Ok(self.renew_allowed)
    }

    fn post_merge_start_allowed(&self, job: &Value) -> Result<bool, ProviderError> {
        assert_eq!(job["post_merge_id"], POST_MERGE);
        Ok(self.start_allowed)
    }

    fn post_merge_checkpoint(&self, job: &Value, request: &Value) -> Result<bool, ProviderError> {
        assert_eq!(job["lease_token"], LEASE);
        let mut state = self.state.lock().unwrap();
        if self.checkpoint_allowed {
            state.checkpoints.push(request.clone());
        } else {
            state.checkpoint_rejections += 1;
        }
        Ok(self.checkpoint_allowed)
    }

    fn post_merge_retry(&self, job: &Value, cleanup: &Value) -> Result<bool, ProviderError> {
        assert_eq!(job["lease_token"], LEASE);
        self.state.lock().unwrap().retries.push(cleanup.clone());
        Ok(self.retry_allowed)
    }

    fn post_merge_finish(
        &self,
        job: &Value,
        status: &str,
        receipt: &Value,
        summary: &str,
    ) -> Result<bool, ProviderError> {
        assert_eq!(job["lease_token"], LEASE);
        if !receipt.is_object() {
            return Err(ProviderError::Other(
                "invalid durable result shape".to_string(),
            ));
        }
        self.state.lock().unwrap().finishes.push((
            status.to_string(),
            receipt.clone(),
            summary.to_string(),
        ));
        Ok(true)
    }
}

struct CommandStep {
    argv: Vec<String>,
    timeout: f64,
    response: Vec<u8>,
}

#[derive(Clone, Default)]
struct Commands(Arc<Mutex<VecDeque<CommandStep>>>);

impl CommandExecutor for Commands {
    fn execute(
        &mut self,
        argv: &[String],
        _environment: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout: f64,
    ) -> PublicationResult<Vec<u8>> {
        let step = self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected Git or Jenkins command: {argv:?}"));
        assert_eq!(step.argv, argv);
        assert_eq!(step.timeout, timeout);
        assert!(cwd.is_none());
        assert!(data.is_none());
        Ok(step.response)
    }
}

impl Commands {
    fn expect(&self, argv: Vec<String>, timeout: f64, response: impl Into<Vec<u8>>) {
        self.0.lock().unwrap().push_back(CommandStep {
            argv,
            timeout,
            response: response.into(),
        });
    }

    fn git(&self, worktree: Option<&Path>, args: &[&str], response: impl Into<Vec<u8>>) {
        let mut argv = vec!["/usr/bin/git".to_string()];
        if let Some(worktree) = worktree {
            argv.extend(["-C".to_string(), worktree.to_string_lossy().into_owned()]);
        }
        argv.extend(args.iter().map(|arg| arg.to_string()));
        self.expect(argv, 45.0, response);
    }

    fn main(&self, repository: &Path, head: &str) {
        self.expect(
            [
                "/usr/bin/gh",
                "api",
                "--method",
                "GET",
                "repos/fixture/project/git/ref/heads/main",
            ]
            .map(str::to_string)
            .to_vec(),
            30.0,
            serde_json::to_vec(
                &json!({"ref":"refs/heads/main","object":{"type":"commit","sha":head}}),
            )
            .unwrap(),
        );
        self.git(
            Some(repository),
            &["rev-parse", "--verify", &format!("{head}^{{commit}}")],
            head,
        );
    }

    fn complete(&self) {
        let steps = self.0.lock().unwrap();
        assert!(
            steps.is_empty(),
            "unexecuted command {:?}",
            steps.front().map(|step| &step.argv)
        );
    }
}

fn delivery_parameters(root: &Path) -> Value {
    json!({
        "owner":"fixture-owner", "worker_id":"fixture-worker",
        "database":{"host":"/var/run/postgresql","port":5432,"name":"forge_agent","user":"forge_coding_reconciler"},
        "projects":{"homelab":{"repository":"fixture/project", "canonical_repo":root.join("repo")}},
        "state_root":root.join("delivery"), "spool_root":root.join("spool"),
        "results_root":root.join("results"), "github_config_dir":root.join("home/.config/gh"),
        "ci_service":{"endpoint":"http://127.0.0.1:8792","token_file":root.join("ci.token")},
        "verifier":root.join("verifier"),
        "verification_profile":SCOPED_PROFILE,
    })
}

struct ConcreteFixture {
    scratch: Scratch,
    config: PublicationConfig,
    selected: DeliveryConfig,
    commands: Commands,
}

struct NoopCiVerifier;

impl CiVerifierPort for NoopCiVerifier {
    fn find(&mut self, _: &str, _: &Value) -> DeliveryResult<Option<(String, Value)>> {
        Ok(None)
    }
    fn submit(&mut self, _: &Value) -> DeliveryResult<i64> {
        Ok(1)
    }
    fn stop(&mut self, _: Option<i64>, _: Option<i64>) -> DeliveryResult<Value> {
        Ok(json!({"stopped": true}))
    }
    fn queue_cancelled_without_build(&mut self, _: &str) -> DeliveryResult<bool> {
        Ok(false)
    }
}

impl ConcreteFixture {
    fn new() -> Self {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let config = config(root);
        let selected = DeliveryConfig::parse(&delivery_parameters(root)).unwrap();
        Self {
            scratch,
            config,
            selected,
            commands: Commands::default(),
        }
    }

    fn canonical(&self) -> &Path {
        &self.selected.projects["homelab"].canonical_repo
    }

    fn provider(&self) -> PostMergeVerificationProvider {
        let cfg = self.selected.clone();
        let ci = Box::new(NoopCiVerifier);
        PostMergeVerificationProvider::new(TrustedDeliveryPort::new(
            cfg,
            ci,
            Box::new(self.commands.clone()),
            None,
        ))
        .unwrap()
    }

    fn worker(&self, store: Arc<Store>) -> PostMergeWorker {
        PostMergeWorker::new(self.config.clone(), store, Box::new(self.provider())).unwrap()
    }

    fn assert_no_verification(&self) {
        assert!(!self.selected.spool_root.exists());
        assert!(!self.selected.results_root.exists());
        self.commands.complete();
    }

    fn preparation_inventory(&self, inventory: impl Into<Vec<u8>>) -> PathBuf {
        self.commands.main(self.canonical(), COMMIT);
        self.commands.git(
            Some(self.canonical()),
            &["rev-parse", "--verify", &format!("{COMMIT}^{{tree}}")],
            TREE,
        );
        let prepare = verification_request(&job())["prepare_action_id"]
            .as_str()
            .unwrap()
            .to_string();
        let quarantine = self
            .selected
            .state_root
            .join("actions")
            .join(prepare)
            .join("quarantine");
        self.commands
            .git(None, &["init", "--bare", &quarantine.to_string_lossy()], "");
        self.commands.main(self.canonical(), COMMIT);
        self.commands.git(
            Some(&quarantine),
            &[
                "-c",
                "credential.helper=!/usr/bin/gh auth git-credential",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                REMOTE,
                COMMIT,
                COMMIT,
                COMMIT,
            ],
            "",
        );
        self.commands.git(
            Some(&quarantine),
            &["rev-parse", &format!("{COMMIT}^{{tree}}")],
            TREE,
        );
        for _ in 0..2 {
            self.commands.git(
                Some(&quarantine),
                &["merge-base", "--all", COMMIT, COMMIT],
                COMMIT,
            );
        }
        self.commands.git(
            Some(&quarantine),
            &["ls-tree", "-r", "-z", "--full-tree", TREE],
            inventory,
        );
        quarantine
    }
}

#[test]
fn main_advancement_supersedes_the_original_claim_before_jenkins_submission() {
    let fixture = ConcreteFixture::new();
    fixture.commands.main(fixture.canonical(), ADVANCED);
    let store = Arc::new(Store::admit());
    store.submit(job());
    let mut worker = fixture.worker(store.clone());

    assert!(worker.run_once().unwrap());
    assert!(!worker.run_once().unwrap());
    let state = store.state.lock().unwrap();
    assert_eq!(
        state.claims,
        ["fixture-worker-post-merge", "fixture-worker-post-merge"]
    );
    assert!(state.checkpoints.is_empty());
    assert!(state.retries.is_empty());
    assert_eq!(state.finishes.len(), 1);
    assert_eq!(state.finishes[0].0, "superseded");
    assert_eq!(
        state.finishes[0].1,
        json!({"observed_main":ADVANCED,"process_started":false})
    );
    assert!(!fixture.selected.state_root.exists());
    fixture.assert_no_verification();
}

#[test]
fn changed_main_tree_is_left_pending_without_retargeting_the_claim() {
    let fixture = ConcreteFixture::new();
    fixture.commands.main(fixture.canonical(), COMMIT);
    fixture.commands.git(
        Some(fixture.canonical()),
        &["rev-parse", "--verify", &format!("{COMMIT}^{{tree}}")],
        ADVANCED,
    );
    let store = Arc::new(Store::admit());
    store.submit(job());
    let failure = fixture.worker(store.clone()).run_once().unwrap_err();
    assert!(
        matches!(failure, ProviderError::Other(ref reason) if reason == "Post-merge immutable tree changed")
    );
    let state = store.state.lock().unwrap();
    assert!(state.checkpoints.is_empty());
    assert_eq!(state.finishes.len(), 1);
    assert_eq!(state.finishes[0].0, "pending");
    assert_eq!(state.finishes[0].1, json!({}));
    assert!(!fixture.selected.state_root.exists());
    fixture.assert_no_verification();
}

#[test]
fn private_main_artifact_produces_a_bounded_failure_without_submitting_verification() {
    let fixture = ConcreteFixture::new();
    let quarantine =
        fixture.preparation_inventory(format!("100644 blob {ADVANCED}\tsettings/.env\0"));
    let protected = b"fixture private text must never enter the receipt";
    fixture.commands.git(
        Some(&quarantine),
        &["cat-file", "blob", ADVANCED],
        protected.as_slice(),
    );
    let store = Arc::new(Store::admit());
    store.submit(job());

    assert!(fixture.worker(store.clone()).run_once().unwrap());
    let state = store.state.lock().unwrap();
    assert!(state.checkpoints.is_empty());
    assert!(state.retries.is_empty());
    assert_eq!(state.finishes.len(), 1);
    let (status, receipt, summary) = &state.finishes[0];
    assert_eq!(status, "failed");
    assert_eq!(receipt["reason"], "source_artifact_rejected");
    assert_eq!(receipt["process_started"], false);
    assert_eq!(receipt["candidate_commit"], COMMIT);
    assert_eq!(receipt["candidate_tree"], TREE);
    let rendered = serde_json::to_string(receipt).unwrap();
    assert!(rendered.contains("settings/.env"));
    assert!(rendered.contains("private_or_generated_artifact"));
    assert!(!rendered.contains("fixture private text"));
    assert!(summary.contains("corrected source successor"));
    assert!(!quarantine.parent().unwrap().join("prepared.json").exists());
    fixture.assert_no_verification();
}

fn lease() -> Result<(), PublicationError> {
    Ok(())
}

#[test]
fn concrete_provider_refuses_invalid_scope_and_unsafe_binding_paths() {
    let fixture = ConcreteFixture::new();
    let mut provider = fixture.provider();
    for (field, invalid) in [
        ("owner_id", "a different owner"),
        ("project_alias", "another-project"),
        ("correlation_id", "a malformed uuid"),
        ("merge_tree", "an invalid tree"),
        ("verification_attempt_id", "an invalid attempt"),
    ] {
        let mut damaged = job();
        damaged[field] = json!(invalid);
        assert!(provider
            .prepare(&damaged, &|| panic!(
                "invalid scope cannot authorize preparation"
            ))
            .is_err());
    }

    let mut candidate = job();
    candidate["verification_attempt_id"] = json!(RETRY);
    let actions = fixture.selected.state_root.join("actions");
    std::fs::create_dir_all(&actions).unwrap();
    let bind_parent = actions.join(RETRY);
    std::os::unix::fs::symlink(&fixture.scratch.0, &bind_parent).unwrap();
    let request = verification_request(&candidate);
    for action in ["prepare", "verify", "cancel"] {
        let result = match action {
            "prepare" => provider.prepare(&candidate, &lease),
            "verify" => provider.verify(&candidate, &request, &lease),
            _ => provider.cancel(&candidate, &request, &lease),
        };
        assert!(matches!(result, Err(ProviderError::Other(ref message))
            if message == "Unsafe post-merge verification state"));
    }
    assert!(!fixture.scratch.0.join("post-merge-binding.json").exists());
    fixture.assert_no_verification();
}

enum Observation {
    Prepare(Value),
    Verify(Result<Value, ProviderError>),
    Cancel(Value),
}

struct Observations {
    steps: Arc<Mutex<VecDeque<Observation>>>,
}

impl PostMergeProviderPort for Observations {
    fn prepare(
        &mut self,
        job: &Value,
        require_start: RequireLease,
    ) -> Result<Value, ProviderError> {
        require_start()?;
        let Some(Observation::Prepare(value)) = self.steps.lock().unwrap().pop_front() else {
            panic!("unexpected preparation");
        };
        assert_eq!(job["post_merge_id"], POST_MERGE);
        Ok(value)
    }

    fn verify(
        &mut self,
        job: &Value,
        request: &Value,
        require_start: RequireLease,
    ) -> Result<Value, ProviderError> {
        require_start()?;
        assert_eq!(request, &verification_request(job));
        let Some(Observation::Verify(value)) = self.steps.lock().unwrap().pop_front() else {
            panic!("unexpected verification");
        };
        value
    }

    fn cancel(
        &mut self,
        job: &Value,
        request: &Value,
        require_lease: RequireLease,
    ) -> Result<Value, ProviderError> {
        require_lease()?;
        assert_eq!(request, &verification_request(job));
        let Some(Observation::Cancel(value)) = self.steps.lock().unwrap().pop_front() else {
            panic!("unexpected cancellation");
        };
        Ok(value)
    }
}

struct ScriptedFixture {
    scratch: Scratch,
    store: Arc<Store>,
    steps: Arc<Mutex<VecDeque<Observation>>>,
    worker: PostMergeWorker,
}

impl ScriptedFixture {
    fn new(store: Store, observations: impl IntoIterator<Item = Observation>) -> Self {
        let scratch = Scratch::new();
        let store = Arc::new(store);
        let steps = Arc::new(Mutex::new(observations.into_iter().collect()));
        let worker = PostMergeWorker::new(
            config(&scratch.0),
            store.clone(),
            Box::new(Observations {
                steps: steps.clone(),
            }),
        )
        .unwrap();
        Self {
            scratch,
            store,
            steps,
            worker,
        }
    }

    fn claim(&mut self, job: Value) -> Result<bool, ProviderError> {
        self.store.submit(job);
        self.worker.run_once()
    }

    fn finish(&self, index: usize) -> (String, Value, String) {
        self.store.state.lock().unwrap().finishes[index].clone()
    }

    fn complete(&self) {
        assert!(self.steps.lock().unwrap().is_empty());
    }
}

fn request_job() -> Value {
    let mut job = job();
    job["request"] = verification_request(&job);
    job
}

fn pass_receipt(request: &Value) -> Value {
    let plan = CiGateContractFactory::new(SCOPED_PROFILE)
        .unwrap()
        .create()
        .plan("main")
        .unwrap();
    let checks: Vec<Value> = plan
        .checks
        .iter()
        .enumerate()
        .map(|(index, argv)| json!({"index":index,"argv":argv,"returncode":0}))
        .collect();
    let mut receipt = json!({
        "provider":"jenkins", "result":"SUCCESS", "coverage":plan.coverage(),
        "version":plan.result_version(), "result_version":plan.result_version(),
        "cleanup_confirmed":true, "expected_main":request["integration_base"],
        "check_receipt_sha256":"a".repeat(64), "log_sha256":"b".repeat(64), "bundle_sha256":"c".repeat(64),
        "checks":checks,
    });
    for key in [
        "action_id",
        "workflow_id",
        "project_alias",
        "candidate_commit",
        "candidate_tree",
        "gate_manifest_sha256",
        "verification_profile",
        "branch_scope",
        "correlation_id",
    ] {
        receipt[key] = request[key].clone();
    }
    receipt
}

fn stopped_without_process(request: &Value) -> Value {
    json!({"provider":"jenkins","target_action_id":request["action_id"],"process_started":false})
}

#[test]
fn worker_persists_exact_preparation_before_polling_and_never_prepares_it_again() {
    let submitted = request_job();
    let request = submitted["request"].clone();
    let receipt = pass_receipt(&request);
    let mut fixture = ScriptedFixture::new(
        Store::admit(),
        [
            Observation::Prepare(json!({"status":"prepared","request":request})),
            Observation::Verify(Ok(json!({"status":"pending","receipt":{"queue_id":17}}))),
            Observation::Verify(Ok(json!({"status":"passed","receipt":receipt}))),
        ],
    );
    assert!(fixture.claim(job()).unwrap());
    assert_eq!(fixture.finish(0).0, "pending");
    assert_eq!(fixture.finish(0).1, json!({"queue_id":17}));
    let saved = fixture.store.state.lock().unwrap().checkpoints[0].clone();
    assert_eq!(saved, request);
    let mut resumed = job();
    resumed["request"] = saved;
    assert!(fixture.claim(resumed).unwrap());
    assert_eq!(fixture.finish(1).0, "passed");
    assert_eq!(fixture.finish(1).1, receipt);
    assert_eq!(fixture.store.state.lock().unwrap().checkpoints.len(), 1);
    fixture.complete();
}

#[test]
fn worker_fences_lease_start_and_checkpoint_before_transport_effects() {
    for (reason, store, should_prepare, pending) in [
        (
            "post_merge_lease_lost",
            Store {
                renew_allowed: false,
                ..Store::admit()
            },
            false,
            false,
        ),
        (
            "post_merge_start_not_authorized",
            Store {
                start_allowed: false,
                ..Store::admit()
            },
            false,
            true,
        ),
        (
            "post_merge_checkpoint_lost",
            Store {
                checkpoint_allowed: false,
                ..Store::admit()
            },
            true,
            true,
        ),
    ] {
        let request = verification_request(&job());
        let steps = should_prepare
            .then(|| Observation::Prepare(json!({"status":"prepared","request":request})));
        let mut fixture = ScriptedFixture::new(store, steps);
        let failure = fixture.claim(job()).unwrap_err();
        assert!(matches!(failure, ProviderError::Publication(ref error) if error.code() == reason));
        let state = fixture.store.state.lock().unwrap();
        assert!(state.checkpoints.is_empty());
        assert_eq!(state.checkpoint_rejections, usize::from(should_prepare));
        assert_eq!(state.finishes.len(), usize::from(pending));
        if pending {
            assert_eq!(state.finishes[0].0, "pending");
        }
        fixture.complete();
    }
}

#[test]
fn worker_rejects_unbound_passes_until_cleanup_has_exact_proof() {
    for (field, changed) in [
        ("candidate_tree", json!(ADVANCED)),
        ("gate_manifest_sha256", json!("d".repeat(64))),
        ("version", json!(4)),
        ("cleanup_confirmed", json!(false)),
        ("check_receipt_sha256", json!("not-a-digest")),
        ("checks", json!([])),
    ] {
        let mut submitted = request_job();
        submitted["retry_unusable_evidence"] = json!(true);
        let mut receipt = pass_receipt(&submitted["request"]);
        receipt[field] = changed;
        let mut fixture = ScriptedFixture::new(
            Store::admit(),
            [Observation::Verify(Ok(
                json!({"status":"passed","receipt":receipt}),
            ))],
        );
        assert!(fixture.claim(submitted).unwrap());
        let (status, receipt, _) = fixture.finish(0);
        assert_eq!(status, "pending");
        assert_eq!(receipt["retry_after_cleanup"], true);
        assert!(receipt["cancellation_required"].is_null());
        assert!(fixture.store.state.lock().unwrap().retries.is_empty());
        fixture.complete();
    }
}

#[test]
fn lost_observation_retains_saved_request_and_retries_only_after_exact_cleanup() {
    let mut submitted = job();
    submitted["retry_unusable_evidence"] = json!(true);
    let request = verification_request(&submitted);
    let mut wrong_cleanup = stopped_without_process(&request);
    wrong_cleanup["target_action_id"] = json!(RETRY);
    let exact_cleanup = stopped_without_process(&request);
    let mut fixture = ScriptedFixture::new(
        Store::admit(),
        [
            Observation::Prepare(json!({"status":"prepared","request":request})),
            Observation::Verify(Err(ProviderError::Publication(PublicationError::new(
                "fixture_observation_unavailable",
            )))),
            Observation::Cancel(json!({"status":"cancelled","receipt":wrong_cleanup})),
            Observation::Cancel(json!({"status":"cancelled","receipt":exact_cleanup})),
        ],
    );
    assert!(fixture.claim(submitted.clone()).is_err());
    submitted["request"] = fixture.store.state.lock().unwrap().checkpoints[0].clone();
    assert_eq!(submitted["request"], request);
    let first = fixture.finish(0);
    assert_eq!(first.0, "pending");
    assert_eq!(first.1["retry_after_cleanup"], true);
    assert!(first.1["failure_summary"]
        .as_str()
        .unwrap()
        .contains("fixture_observation_unavailable"));

    submitted["receipt"] = first.1.clone();
    assert!(fixture.claim(submitted.clone()).unwrap());
    let second = fixture.finish(1);
    assert_eq!(second.0, "pending");
    assert_eq!(second.1["retry_after_cleanup"], true);
    assert_eq!(second.1["failure_summary"], first.1["failure_summary"]);
    assert!(fixture.store.state.lock().unwrap().retries.is_empty());

    submitted["receipt"] = second.1;
    assert!(fixture.claim(submitted).unwrap());
    let state = fixture.store.state.lock().unwrap();
    assert_eq!(state.retries, [exact_cleanup]);
    assert_eq!(state.finishes.len(), 2);
    assert_eq!(state.checkpoints, [request]);
    fixture.complete();
}

#[test]
fn operator_and_expiry_cancellation_do_not_spend_retry_allowance() {
    for field in ["cancel_requested", "deadline_expired"] {
        let mut submitted = request_job();
        submitted[field] = json!(true);
        submitted["retry_unusable_evidence"] = json!(true);
        submitted["receipt"] =
            json!({"retry_after_cleanup":true,"failure_summary":"original failure"});
        let cleanup = stopped_without_process(&submitted["request"]);
        let mut fixture = ScriptedFixture::new(
            Store::admit(),
            [Observation::Cancel(
                json!({"status":"cancelled","receipt":cleanup}),
            )],
        );
        assert!(fixture.claim(submitted).unwrap());
        assert_eq!(
            fixture.finish(0),
            (
                "failed".to_string(),
                cleanup,
                "original failure".to_string()
            )
        );
        assert!(fixture.store.state.lock().unwrap().retries.is_empty());
        fixture.complete();
    }

    let mut unsubmitted = job();
    unsubmitted["cancel_requested"] = json!(true);
    let mut fixture = ScriptedFixture::new(Store::admit(), []);
    assert!(fixture.claim(unsubmitted).unwrap());
    assert_eq!(fixture.finish(0).0, "failed");
    assert_eq!(fixture.finish(0).1, json!({"process_started":false}));
    fixture.complete();
}

struct NoArtifactRead;

impl GitArtifactGitPort for NoArtifactRead {
    fn run_git(
        &self,
        _repository: &Path,
        _args: &[&str],
        _timeout_seconds: f64,
    ) -> Result<Vec<u8>, String> {
        panic!("factory must not read candidate artifacts during config admission")
    }
}

#[test]
fn post_merge_factory_enforces_exact_project_and_config_scope_before_using_transport() {
    let fixture = ConcreteFixture::new();
    let selection_path = fixture
        .config
        .post_merge_jenkins_delivery_config
        .as_ref()
        .unwrap();
    let original = delivery_parameters(&fixture.scratch.0);
    for (field, value, error) in [
        (
            "verification_profile",
            json!(LEGACY_PROFILE),
            "Post-merge CI configuration scope changed",
        ),
        (
            "owner",
            json!("another-owner"),
            "Post-merge CI configuration scope changed",
        ),
        (
            "github_config_dir",
            json!(fixture.scratch.0.join("other-gh")),
            "Post-merge CI configuration scope changed",
        ),
        (
            "projects",
            json!({"other":{"repository":"fixture/project","canonical_repo": fixture.canonical()}}),
            "Post-merge CI configuration scope changed",
        ),
        (
            "projects",
            json!({"homelab":{"repository":"fixture/other","canonical_repo": fixture.canonical()}}),
            "Post-merge CI project scope changed",
        ),
        (
            "projects",
            json!({"homelab":{"repository":"fixture/project","canonical_repo": fixture.scratch.0.join("other-source")}}),
            "Post-merge CI project scope changed",
        ),
    ] {
        let mut selection = original.clone();
        selection[field] = value;
        durable_json(selection_path, &selection, 0o600).unwrap();
        let constructor = PostMergeProviderFactory {
            config: fixture.config.clone(),
        };
        assert!(matches!(
            constructor.create(
                Box::new(fixture.commands.clone()),
                Arc::new(NoArtifactRead),
            ),
            Err(ProviderError::Other(ref message)) if message == error
        ));
    }

    durable_json(selection_path, &original, 0o600).unwrap();
    let constructor = PostMergeProviderFactory {
        config: fixture.config.clone(),
    };
    assert!(matches!(
        constructor.create(
            Box::new(fixture.commands.clone()),
            Arc::new(NoArtifactRead),
        ),
        Err(ProviderError::Other(ref message)) if message == "Unsafe delivery file"
    ));
    assert!(!fixture.config.state_root().join("post-merge-ci").exists());
    fixture.assert_no_verification();
}

struct NoStageEvidence;

impl StageEvidencePort for NoStageEvidence {
    fn record_stage_evidence(
        &mut self,
        _evidence: &Value,
        _chunks: &[Value],
    ) -> Result<Value, ProviderError> {
        panic!("indirect result bytes must not enter stage telemetry")
    }
}

#[test]
fn verified_result_does_not_import_stage_telemetry_from_a_symlink() {
    let submitted = request_job();
    let receipt = pass_receipt(&submitted["request"]);
    let mut fixture = ScriptedFixture::new(
        Store::admit(),
        [Observation::Verify(Ok(
            json!({"status":"passed","receipt":receipt}),
        ))],
    );
    let evidence = fixture.scratch.0.join("results");
    std::fs::create_dir(&evidence).unwrap();
    let invalid_receipt = fixture.scratch.0.join("outside-result.json");
    std::fs::write(&invalid_receipt, b"untrusted result bytes").unwrap();
    std::os::unix::fs::symlink(
        &invalid_receipt,
        evidence.join(format!("{POST_MERGE}.json")),
    )
    .unwrap();
    fixture.worker.stage_evidence = Some(StageEvidenceContext {
        results_root: Some(evidence),
        job_name: "fixture-main".to_string(),
        port: Box::new(NoStageEvidence),
    });

    assert!(fixture.claim(submitted).unwrap());
    assert_eq!(fixture.finish(0).0, "passed");
    assert_eq!(fixture.finish(0).1, receipt);
    assert_eq!(
        std::fs::read(&invalid_receipt).unwrap(),
        b"untrusted result bytes"
    );
    fixture.complete();
}
