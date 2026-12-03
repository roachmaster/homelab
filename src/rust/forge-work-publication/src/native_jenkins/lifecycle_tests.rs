use super::*;
use crate::jenkins_lifecycle::{LifecycleTracker, INTENT_PREFIX, INTENT_SUFFIX, LIFECYCLE_KINDS};
use crate::publication_clients::{CommandExecutor, PublicationResult};
use crate::trusted_delivery::{DeliveryConfig, DeliveryError, ForgeJenkinsPort};
use crate::verification::VerificationReport;
use forge_work_worker::error::WorkerError;
use forge_work_worker::lease::Lease;
use forge_work_worker::review_ports::{ChecksPort, VerificationReportData};
use forge_work_worker::types::{Invocation, StopProof};
use std::collections::BTreeMap;
use std::os::unix::fs::DirBuilderExt;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use uuid::Uuid;

#[path = "source_publication_tests.rs"]
mod source_publication;

const ACTION: &str = "10000000-0000-4000-8000-000000000001";
const WORKFLOW: &str = "10000000-0000-4000-8000-000000000002";
const REVIEW: &str = "10000000-0000-4000-8000-000000000003";
const TASK: &str = "10000000-0000-4000-8000-000000000004";
const CORRELATION: &str = "10000000-0000-4000-8000-000000000005";

fn intent_filename(kind: &str) -> String {
    format!("{INTENT_PREFIX}{kind}{INTENT_SUFFIX}")
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("forge-native-ci-{}", Uuid::new_v4()));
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

struct NoCommand;

impl CommandExecutor for NoCommand {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        _cwd: Option<&Path>,
        _data: Option<&[u8]>,
        _timeout: f64,
    ) -> PublicationResult<Vec<u8>> {
        panic!("unexpected external process: {argv:?}")
    }
}

struct NoSupervisor;

impl SupervisorPort for NoSupervisor {
    fn enforces_coding_sandbox(&self) -> bool {
        true
    }

    fn argv(&mut self, _: &Lease, _: &Invocation) -> Result<Vec<String>, WorkerError> {
        panic!("the admitted Jenkins lifecycle must not launch a local command")
    }

    fn proof(&mut self, _: &str) -> Result<StopProof, WorkerError> {
        panic!("unexpected local scope query")
    }

    fn stop(&mut self, _: &str) -> Result<StopProof, WorkerError> {
        panic!("unexpected local scope stop")
    }
}

#[derive(Default)]
struct Trace {
    renewals: VecDeque<Result<bool, PublicationError>>,
    bindings: VecDeque<Value>,
    stage_evidence: Vec<Value>,
    renew_calls: usize,
    scope_acquisitions: usize,
    scope_context: Option<Value>,
    branch_receipts: Vec<Value>,
    branch_events: VecDeque<Value>,
    drain_calls: usize,
    waits: Vec<f64>,
    now: f64,
}

struct Store(Arc<Mutex<Trace>>);

impl NativeCiStorePort for Store {
    fn review_renew(&mut self, job: &Value) -> Result<bool, PublicationError> {
        assert_eq!(job["review_id"], REVIEW);
        let mut trace = self.0.lock().unwrap();
        trace.renew_calls += 1;
        trace
            .renewals
            .pop_front()
            .expect("unscripted lease renewal")
    }

    fn native_ci_acquire_context(&mut self, job: &Value) -> Result<Value, PublicationError> {
        assert_eq!(job["review_id"], REVIEW);
        let mut trace = self.0.lock().unwrap();
        trace.scope_acquisitions += 1;
        trace
            .scope_context
            .clone()
            .ok_or_else(|| err("fixture_candidate_context_mismatch"))
    }

    fn native_ci_binding(&mut self, scope: &Value) -> Result<Value, PublicationError> {
        assert_eq!(scope["review_id"], REVIEW);
        assert_eq!(scope["task_id"], TASK);
        let mut trace = self.0.lock().unwrap();
        Ok(trace
            .bindings
            .pop_front()
            .expect("unscripted binding lookup"))
    }

    fn native_branch_published(
        &mut self,
        job: &Value,
        receipt: &Value,
    ) -> Result<Value, PublicationError> {
        assert_eq!(job["review_id"], REVIEW);
        let mut trace = self.0.lock().unwrap();
        trace.branch_receipts.push(receipt.clone());
        Ok(trace
            .branch_events
            .pop_front()
            .expect("unexpected branch publication"))
    }

    fn native_agent_branch_published(
        &mut self,
        _: &Value,
        _: &Value,
    ) -> Result<Value, PublicationError> {
        panic!("unexpected agent branch publication")
    }

    fn task_branch_scope(&mut self, _: &str, _: &str) -> Result<Option<Value>, PublicationError> {
        panic!("unexpected branch lookup")
    }

    fn record_jenkins_stage_evidence(
        &mut self,
        evidence: &Value,
        chunks: &[Value],
    ) -> Result<Value, PublicationError> {
        assert!(chunks.is_empty());
        self.0.lock().unwrap().stage_evidence.push(evidence.clone());
        Ok(Value::Null)
    }
}

#[derive(Debug)]
enum Exchange {
    Observe(DeliveryResult<Value>),
    Cancel(DeliveryResult<Value>),
}

struct Script {
    expected: Value,
    exchanges: Arc<Mutex<VecDeque<Exchange>>>,
}

impl VerificationTransport for Script {
    fn observe(
        &mut self,
        _: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        assert_eq!(request, &self.expected);
        let step = self.exchanges.lock().unwrap().pop_front();
        let Some(Exchange::Observe(response)) = step else {
            panic!("unscripted verification request: {step:?}");
        };
        require_lease()?;
        response
    }

    fn cancel(
        &mut self,
        _: &mut TrustedDeliveryPort,
        request: &Value,
        require_lease: &RequireLease<'_>,
    ) -> DeliveryResult<Value> {
        let cancel_id = Uuid::new_v5(&Uuid::parse_str(ACTION).unwrap(), b"cancel").to_string();
        assert_eq!(
            request,
            &json!({
                "action_id": cancel_id,
                "workflow_id": WORKFLOW,
                "project_alias": "homelab",
                "target_kind": "verify",
                "target_action_id": ACTION,
                "target_request": self.expected,
            })
        );
        let step = self.exchanges.lock().unwrap().pop_front();
        let Some(Exchange::Cancel(response)) = step else {
            panic!("unscripted cancellation request: {step:?}");
        };
        require_lease()?;
        response
    }
}

struct Fixture {
    owner: NativeJenkinsVerification,
    trace: Arc<Mutex<Trace>>,
    exchanges: Arc<Mutex<VecDeque<Exchange>>>,
    binding: Value,
    stop: Arc<AtomicBool>,
    tracker: Option<LifecycleTracker>,
    _scratch: Scratch,
}

impl Fixture {
    fn new() -> Self {
        let scratch = Scratch::new();
        let root = &scratch.0;
        let worker = forge_work_worker::config::parse_config(&json!({
            "worker_id": "fixture-worker", "owner": "fixture-owner",
            "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "fixture"},
            "account": {"user": "fixture", "uid": 1000, "gid": 1000, "home": root.join("home")},
            "workspace_root": root.join("workspaces"), "state_root": root.join("state"),
            "projects": {"homelab": root.join("repo")},
            "profiles": {"codex-primary": {"backend": "codex", "model": "fixture", "modes": ["plan"]}},
            "binaries": {"codex": "/usr/bin/false"},
            "autonomous_projects": ["homelab"],
        }))
        .unwrap();
        let config = crate::publication_config::parse_config(
            &json!({
                "worker_config": root.join("worker.json"),
                "repositories": {"homelab": "fixture/project"},
                "github_config_dir": root.join("home/.config/gh"),
            }),
            &worker,
            None,
        )
        .unwrap();
        let selected = DeliveryConfig::parse(&json!({
            "owner": "fixture-owner", "worker_id": "fixture-worker",
            "database": {"host": "/var/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_reconciler"},
            "projects": {"homelab": {"repository": "fixture/project", "canonical_repo": root.join("repo")}},
            "state_root": root.join("delivery"), "spool_root": root.join("spool"), "results_root": root.join("results"),
            "github_config_dir": root.join("home/.config/gh"),
            "jenkins_binary": root.join("jenkins"), "jenkins_binary_sha256": "a".repeat(64),
            "jenkins_config": root.join("jenkins.json"), "verifier": root.join("verify"),
        }))
        .unwrap();
        let jenkins = ForgeJenkinsPort::new(selected.clone(), Box::new(NoCommand), None);
        let delivery = TrustedDeliveryPort::new(selected, jenkins, Box::new(NoCommand), None);
        let git = GitRepositoryProvider::new(config.clone(), Box::new(NoCommand), None, None);
        let candidate_git =
            GitRepositoryProvider::new(config.clone(), Box::new(NoCommand), None, None);
        let candidates = ReviewedCandidateProvider::new(
            root.join("reviews"),
            json!(config.checks),
            json!(config.required_hosted_checks),
            LEGACY_PROFILE.to_string(),
            BTreeMap::new(),
            Box::new(candidate_git),
            None,
        );
        let trace = Arc::new(Mutex::new(Trace::default()));
        let exchanges = Arc::new(Mutex::new(VecDeque::new()));
        let mut owner = NativeJenkinsVerification::new(
            config,
            Box::new(Store(trace.clone())),
            git,
            candidates,
            delivery,
            Box::new(NoSupervisor),
        )
        .unwrap();
        let request = json!({
            "action_id": ACTION, "workflow_id": WORKFLOW, "project_alias": "homelab",
            "verification_profile": LEGACY_PROFILE, "branch_scope": "detached",
            "candidate_commit": "a".repeat(40), "source_branch": "feature/codex",
        });
        let binding = json!({
            "version": VERSION,
            "request": request,
            "scope": {"review_id": REVIEW, "task_id": TASK, "workflow_id": WORKFLOW,
                "project_alias": "homelab", "correlation_id": CORRELATION},
        });
        owner.transport = Box::new(Script {
            expected: request,
            exchanges: exchanges.clone(),
        });
        let directory = owner.directory(ACTION).unwrap();
        write_json(&directory.join("native-binding.json"), &binding).unwrap();
        let tracker = LifecycleTracker::new(
            directory,
            ACTION,
            "homelab",
            "main",
            &owner.delivery.config.jenkins_job,
            &"a".repeat(40),
            None,
            Some(CORRELATION.into()),
            Some("feature/codex".into()),
            Some("detached".into()),
        );
        let clock = trace.clone();
        owner.set_clock(Box::new(move || clock.lock().unwrap().now));
        let wait = trace.clone();
        owner.set_wait(Box::new(move |seconds| {
            let mut trace = wait.lock().unwrap();
            trace.waits.push(seconds);
            trace.now += seconds;
        }));
        let drain = trace.clone();
        owner.set_drain(Some(Box::new(move || {
            drain.lock().unwrap().drain_calls += 1
        })));
        Self {
            owner,
            trace,
            exchanges,
            binding,
            stop: Arc::new(AtomicBool::new(false)),
            tracker: Some(tracker),
            _scratch: scratch,
        }
    }

    fn script(
        &self,
        renewals: impl IntoIterator<Item = Result<bool, PublicationError>>,
        exchanges: impl IntoIterator<Item = Exchange>,
    ) {
        self.trace.lock().unwrap().renewals.extend(renewals);
        self.exchanges.lock().unwrap().extend(exchanges);
    }

    fn run(&mut self, deadline: f64) -> Result<VerificationReport, NativeRunError> {
        let mut store = self.owner.take_store();
        let result = self.owner.run_loop(
            &json!({"review_id": REVIEW}),
            &self.binding,
            &mut store,
            &self.stop,
            deadline,
            &mut self.tracker,
        );
        self.owner.store = store;
        assert!(self.trace.lock().unwrap().renewals.is_empty());
        assert!(self.exchanges.lock().unwrap().is_empty());
        result
    }

    fn path(&self, name: &str) -> PathBuf {
        self.owner.directory(ACTION).unwrap().join(name)
    }

    fn read(&self, name: &str) -> Value {
        read_json(
            &self.path(name),
            Some(crate::durable_files::effective_uid()),
        )
        .unwrap()
    }

    fn terminal(&self, failed_check: Option<usize>, cleanup: bool) -> Value {
        let checks: Vec<Value> = self
            .owner
            .config
            .checks
            .iter()
            .enumerate()
            .take(failed_check.map_or(self.owner.config.checks.len(), |index| index + 1))
            .map(|(index, argv)| json!({
                "index": index, "argv": argv, "returncode": if Some(index) == failed_check { 5 } else { 0 },
            }))
            .collect();
        json!({
            "status": if failed_check.is_some() { "failed" } else { "passed" },
            "receipt": {
                "build_number": 13, "queue_id": 7, "cleanup_confirmed": cleanup, "checks": checks,
            },
            "summary": "Fixed-gate receipt from the transport fixture.",
        })
    }
}

fn confirmation() -> Value {
    json!({
        "status": "cancelled",
        "receipt": {"target_action_id": ACTION, "cleanup_confirmed": true, "build_number": 13, "queue_id": 7},
    })
}

fn expect_failure(result: Result<VerificationReport, NativeRunError>) -> VerificationReportData {
    match result {
        Err(NativeRunError::Failure(failure)) => *failure.report,
        other => panic!("expected a structured verification failure, got {other:?}"),
    }
}

#[test]
fn pending_observations_retain_one_action_through_success_and_persist_stage_evidence() {
    let mut fixture = Fixture::new();
    let terminal = fixture.terminal(None, true);
    fixture.script(
        [Ok(true), Ok(true), Ok(true), Ok(true), Ok(true), Ok(true)],
        [
            Exchange::Observe(Ok(json!({"status":"pending", "receipt":{"queue_id":7}}))),
            Exchange::Observe(Ok(
                json!({"status":"pending", "receipt":{"queue_id":7, "build_number":13}}),
            )),
            Exchange::Observe(Ok(terminal.clone())),
        ],
    );

    let report = fixture.run(30.0).unwrap();
    assert!(report.checks_passed);
    assert!(report.cleanup_confirmed);
    assert!(report
        .checks
        .iter()
        .all(|check| check["status"] == "passed"));
    assert_eq!(fixture.read("observation.json"), terminal);
    assert!(!fixture.path("cancel-intent.json").exists());
    for kind in LIFECYCLE_KINDS {
        let intent = fixture.read(&intent_filename(kind));
        assert_eq!(intent["event_kind"], kind);
        assert_eq!(intent["queue_id"], 7);
    }
    let trace = fixture.trace.lock().unwrap();
    assert_eq!(trace.drain_calls, 2);
    assert_eq!(trace.waits, [2.0, 2.0]);
    assert_eq!(trace.renew_calls, 6);
    assert_eq!(
        trace.stage_evidence.len(),
        fixture.owner.config.checks.len()
    );
    for (index, evidence) in trace.stage_evidence.iter().enumerate() {
        assert_eq!(evidence["stage_index"], index as i64);
        assert_eq!(evidence["action_id"], ACTION);
        assert_eq!(evidence["status"], "passed");
    }
}

#[test]
fn stage_persistence_ignores_sidecars_changed_since_the_transport_observation() {
    let mut fixture = Fixture::new();
    let mut terminal = fixture.terminal(None, true);
    let observed_hash = "d".repeat(64);
    terminal["receipt"]["check_receipt_sha256"] = json!(observed_hash);
    terminal["receipt"]["log_sha256"] = json!("e".repeat(64));
    let mut changed = terminal["receipt"].clone();
    changed["checks"][0]["returncode"] = json!(99);
    let results = &fixture.owner.delivery.config.results_root;
    write_json(&results.join(format!("{ACTION}.json")), &changed).unwrap();
    std::fs::write(results.join(format!("{ACTION}.log")), b"unbound local log").unwrap();

    fixture.script([Ok(true), Ok(true)], [Exchange::Observe(Ok(terminal))]);
    assert!(fixture.run(30.0).unwrap().checks_passed);
    let trace = fixture.trace.lock().unwrap();
    assert_eq!(trace.stage_evidence[0]["status"], "passed");
    assert_eq!(trace.stage_evidence[0]["returncode"], 0);
    assert_eq!(trace.stage_evidence[0]["receipt_sha256"], observed_hash);
    assert_eq!(trace.stage_evidence[0]["log_byte_count"], 0);
}

#[test]
fn failed_gate_keeps_the_exact_failed_check_and_unrun_tail() {
    let mut fixture = Fixture::new();
    let terminal = fixture.terminal(Some(0), true);
    fixture.script(
        [Ok(true), Ok(true)],
        [Exchange::Observe(Ok(terminal.clone()))],
    );
    let report = expect_failure(fixture.run(30.0));
    assert_eq!(report.code, "verification_failed");
    assert!(report.cleanup_confirmed);
    assert_eq!(report.checks[0]["status"], "failed");
    assert!(report.checks[1..]
        .iter()
        .all(|check| check["status"] == "not_run"));
    assert_eq!(fixture.read("observation.json"), terminal);
    assert!(!fixture.path("cancel-intent.json").exists());
}

#[test]
fn lease_loss_during_observation_waits_for_cleanup_with_controlled_ticks() {
    let mut fixture = Fixture::new();
    fixture.script(
        [Ok(true), Ok(false)],
        [
            Exchange::Observe(Ok(json!({"status":"pending"}))),
            Exchange::Cancel(Ok(json!({"status":"pending"}))),
            Exchange::Cancel(Ok(confirmation())),
        ],
    );
    let report = expect_failure(fixture.run(30.0));
    assert_eq!(report.code, "verification_timeout_or_cancelled");
    assert!(report.cleanup_confirmed);
    assert_eq!(fixture.read("cancel-intent.json")["action_id"], ACTION);
    assert_eq!(fixture.read("cancel-observation.json"), confirmation());
    assert!(!fixture.path("observation.json").exists());
    let terminal_intent = fixture.read(&intent_filename("build_completed"));
    assert_eq!(terminal_intent["build_result"], "aborted");
    assert_eq!(fixture.trace.lock().unwrap().waits, [0.2]);
}

#[test]
fn stop_signal_and_expired_deadline_cancel_without_an_observation() {
    for stop in [false, true] {
        let mut fixture = Fixture::new();
        fixture.stop.store(stop, Ordering::SeqCst);
        fixture.script(
            (!stop).then_some(Ok(true)),
            [Exchange::Cancel(Ok(json!({
                "status":"cancelled", "receipt":{"process_started":false},
            })))],
        );
        let report = expect_failure(fixture.run(if stop { 30.0 } else { 0.0 }));
        assert_eq!(report.code, "verification_timeout_or_cancelled");
        assert!(report.cleanup_confirmed);
        assert!(!fixture.path("observation.json").exists());
        assert_eq!(
            fixture.trace.lock().unwrap().renew_calls,
            usize::from(!stop)
        );
        assert!(!fixture.path(&intent_filename("build_completed")).exists());
    }
}

#[test]
fn observation_error_retains_cancellation_intent_and_reports_unproven_cleanup() {
    let mut fixture = Fixture::new();
    fixture.owner.cleanup_timeout = 0.2;
    fixture.script(
        [Ok(true), Ok(true)],
        [
            Exchange::Observe(Err(DeliveryError::Unavailable(
                "fixture transport failed".into(),
            ))),
            Exchange::Cancel(Err(DeliveryError::Unavailable(
                "fixture cleanup unavailable".into(),
            ))),
            Exchange::Cancel(Ok(json!({"status":"pending"}))),
        ],
    );
    let report = expect_failure(fixture.run(30.0));
    assert_eq!(report.code, "verification_process_unavailable");
    assert!(!report.cleanup_confirmed);
    assert!(report
        .checks
        .iter()
        .all(|check| check["status"] == "not_run"));
    assert_eq!(
        fixture.read("cancel-intent.json")["scope"]["review_id"],
        REVIEW
    );
    assert_eq!(fixture.read("cancel-observation.json")["status"], "pending");
    assert!(!fixture.path("observation.json").exists());
    assert_eq!(fixture.trace.lock().unwrap().waits, [0.2]);
}

#[test]
fn passing_receipt_without_original_cleanup_is_not_a_passing_run() {
    let mut fixture = Fixture::new();
    let passing = fixture.terminal(None, false);
    fixture.script(
        [Ok(true), Ok(true)],
        [
            Exchange::Observe(Ok(passing)),
            Exchange::Cancel(Ok(confirmation())),
        ],
    );
    let report = expect_failure(fixture.run(30.0));
    assert_eq!(report.code, "verification_scope_unstopped");
    assert!(!report.checks_passed);
    assert!(report.cleanup_confirmed);
    assert!(report
        .checks
        .iter()
        .all(|check| check["status"] == "passed"));
    assert_eq!(fixture.read("cancel-observation.json"), confirmation());
}

#[test]
fn mismatched_cancel_binding_denies_transport_and_keeps_the_durable_intent() {
    let mut fixture = Fixture::new();
    fixture.owner.cleanup_timeout = 0.0;
    fixture.stop.store(true, Ordering::SeqCst);
    let mut on_disk = fixture.binding.clone();
    on_disk["scope"]["review_id"] = json!(TASK);
    write_json(&fixture.path("native-binding.json"), &on_disk).unwrap();
    // The transport entry must call the supplied fence before the external effect.
    fixture.script([], [Exchange::Cancel(Ok(confirmation()))]);
    let report = expect_failure(fixture.run(30.0));
    assert!(!report.cleanup_confirmed);
    assert_eq!(fixture.read("native-binding.json"), on_disk);
    assert_eq!(
        fixture.read("cancel-intent.json")["scope"]["review_id"],
        REVIEW
    );
    assert!(!fixture.path("cancel-observation.json").exists());
}

#[test]
fn preparation_failure_through_checks_port_returns_an_empty_structured_report() {
    let mut fixture = Fixture::new();
    let failure = ChecksPort::run(
        &mut fixture.owner,
        &json!({"review_id": REVIEW}),
        Path::new("/unused-candidate"),
        &fixture.stop,
    )
    .unwrap_err();
    assert_eq!(failure.report.code, "fixture_candidate_context_mismatch");
    assert!(!failure.report.checks_passed);
    assert!(failure.report.checks.is_empty());
    assert_eq!(failure.report.findings.len(), 1);
    assert_eq!(fixture.trace.lock().unwrap().scope_acquisitions, 1);
    assert!(!fixture.path("observation.json").exists());
}

#[path = "reconciliation_tests.rs"]
mod reconciliation;

fn retain_reviewed_binding(fixture: &mut Fixture) -> Value {
    let head = fixture.binding["request"]["candidate_commit"].clone();
    let scope = &mut fixture.binding["scope"];
    scope["owner_id"] = json!("fixture-owner");
    scope["attempt_id"] = json!("10000000-0000-4000-8000-000000000006");
    fixture.binding["transport_sha256"] = json!(bind_transport(fixture));
    write_json(&fixture.path("native-binding.json"), &fixture.binding).unwrap();
    write_json(
        &fixture.owner.index_path(REVIEW).unwrap(),
        &json!({"version":fixture.owner.version,"action_id":ACTION}),
    )
    .unwrap();
    let manifest = json!({
        "review_id": REVIEW, "task_id": TASK, "candidate_commit": head,
        "checks_passed":true, "native_ci": fixture.binding,
    });
    std::fs::create_dir_all(fixture.owner.candidates.directory(REVIEW).unwrap()).unwrap();
    fixture
        .owner
        .candidates
        .record(&json!({"review_id": REVIEW}), &manifest)
        .unwrap();
    json!({
        "source_review_id": REVIEW, "review_id": REVIEW, "task_id": TASK,
        "candidate_commit": head, "integration_base": "b".repeat(40),
    })
}

fn bind_transport(fixture: &Fixture) -> String {
    write_json(
        &fixture.owner.delivery.config.jenkins_config,
        &json!({"fixture":true}),
    )
    .unwrap();
    fixture.owner.transport_digest().unwrap()
}

#[test]
fn reviewed_binding_exposes_an_exact_completed_build_and_refuses_retargeting() {
    let mut fixture = Fixture::new();
    let mut job = retain_reviewed_binding(&mut fixture);
    let result = fixture.terminal(None, true);
    fixture.script([Ok(true), Ok(true)], [Exchange::Observe(Ok(result))]);
    assert!(fixture.run(30.0).unwrap().checks_passed);

    let reference = fixture.owner.build_reference(&job).unwrap();
    assert_eq!(reference["provider"], "jenkins");
    assert_eq!(reference["action_id"], ACTION);
    assert_eq!(reference["build_number"], 13);
    assert_eq!(reference["queue_id"], 7);

    job["candidate_commit"] = json!("b".repeat(40));
    assert_eq!(
        fixture.owner.build_reference(&job).unwrap_err().code(),
        "native_ci_existing_binding_required"
    );
    assert!(fixture.exchanges.lock().unwrap().is_empty());
}

#[test]
fn failed_or_unclean_observations_keep_failure_context_without_a_completed_build_reference() {
    let mut fixture = Fixture::new();
    let job = retain_reviewed_binding(&mut fixture);
    for (status, cleanup, number) in [
        ("pending", true, 13),
        ("failed", true, 13),
        ("passed", false, 13),
        ("passed", true, 0),
    ] {
        write_json(
            &fixture.path("observation.json"),
            &json!({"status":status,"receipt":{"build_number":number,"queue_id":7,"cleanup_confirmed":cleanup}}),
        )
        .unwrap();
        assert_eq!(
            fixture.owner.build_reference(&job).unwrap_err().code(),
            "native_ci_completed_build_required"
        );
        let context = fixture.owner.failure_context(&job).unwrap();
        if number > 0 {
            let context = context.unwrap();
            assert_eq!(context["build"]["action_id"], ACTION);
            assert_eq!(context["build"]["build_number"], number);
            assert_eq!(context["tested_candidate"], job["candidate_commit"]);
        } else {
            assert!(context.is_none());
        }
    }
}

#[test]
fn scoped_action_rejects_drift_in_configured_commands_and_frozen_logical_policy() {
    let mut fixture = Fixture::new();
    fixture.owner.contract = CiGateContractFactory::new(SCOPED_PROFILE).unwrap().create();
    fixture.owner.version = binding_version(SCOPED_PROFILE).unwrap();
    let plan = fixture.owner.contract.plan("detached").unwrap();
    fixture.owner.config.checks = plan.checks.clone();
    fixture.owner.config.required_hosted_checks = plan.required_hosted_checks();
    let mut binding = fixture.binding.clone();
    binding["version"] = json!(fixture.owner.version);
    binding["request"]["verification_profile"] = json!(SCOPED_PROFILE);
    binding["transport_sha256"] = json!(bind_transport(&fixture));
    binding["logical_checks"] = json!(plan.logical_checks);
    binding["policy_required_hosted_checks"] = json!(plan.logical_checks);
    let path = fixture.path("native-binding.json");
    write_json(&path, &binding).unwrap();
    assert_eq!(fixture.owner.read_binding(ACTION).unwrap(), binding);

    fixture.owner.config.checks.clear();
    assert_eq!(
        fixture.owner.read_binding(ACTION).unwrap_err().code(),
        "native_ci_configured_scope_changed"
    );
    fixture.owner.config.checks = plan.checks;
    binding["logical_checks"] = json!(["different-gate"]);
    write_json(&path, &binding).unwrap();
    assert_eq!(
        fixture.owner.read_binding(ACTION).unwrap_err().code(),
        "native_ci_policy_scope_changed"
    );
}

struct ReadOpenPr {
    head: String,
    branch: String,
    calls: Arc<Mutex<usize>>,
}

impl CommandExecutor for ReadOpenPr {
    fn execute(
        &mut self,
        argv: &[String],
        _env: &[(String, String)],
        cwd: Option<&Path>,
        data: Option<&[u8]>,
        timeout: f64,
    ) -> PublicationResult<Vec<u8>> {
        assert_eq!(
            argv,
            [
                "/usr/bin/gh",
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                "--header",
                "Accept: application/vnd.github+json",
                "repos/fixture/project/pulls/24",
            ]
        );
        assert!(cwd.is_none());
        assert!(data.is_none());
        assert_eq!(timeout, 60.0);
        *self.calls.lock().unwrap() += 1;
        Ok(serde_json::to_vec(&json!({
            "number":24, "html_url":"https://github.com/fixture/project/pull/24",
            "state":"open", "merged_at":null,
            "head": {"ref":self.branch,"sha":self.head,"repo":{"full_name":"fixture/project"}},
            "base": {"ref":"main","repo":{"full_name":"fixture/project"}},
        }))
        .unwrap())
    }
}

fn hosted_job(fixture: &mut Fixture) -> (Value, Arc<Mutex<usize>>) {
    let calls = Arc::new(Mutex::new(0));
    let head = fixture.binding["request"]["candidate_commit"]
        .as_str()
        .unwrap()
        .to_string();
    fixture.owner.client = Some(GitHubPullRequestClient::new(
        fixture.owner.config.clone(),
        Box::new(ReadOpenPr {
            head: head.clone(),
            branch: format!("forge/task-{REVIEW}"),
            calls: calls.clone(),
        }),
    ));
    (
        json!({
            "project_alias":"homelab", "target_publication_id": REVIEW,
            "candidate_commit":head, "pr_url":"https://github.com/fixture/project/pull/24",
        }),
        calls,
    )
}

#[test]
fn hosted_observation_keeps_the_saved_action_when_pending_then_complete() {
    let mut fixture = Fixture::new();
    let (job, pr_reads) = hosted_job(&mut fixture);
    let journal = fixture.path("jenkins.json");
    assert_eq!(
        fixture
            .owner
            .observe_saved_action(&job, &fixture.binding)
            .unwrap_err()
            .code(),
        "native_ci_submission_journal_required",
    );
    assert_eq!(*pr_reads.lock().unwrap(), 0);

    write_json(&journal, &json!({"post_started":true,"queue_id":7})).unwrap();
    let initial = std::fs::read(&journal).unwrap();
    let passed = fixture.terminal(None, true);
    fixture.trace.lock().unwrap().bindings.extend([
        json!({"active":true,"candidate_commit":job["candidate_commit"]}),
        json!({"active":true,"candidate_commit":job["candidate_commit"]}),
    ]);
    fixture.script(
        [],
        [
            Exchange::Observe(Ok(json!({"status":"pending", "receipt":{"queue_id":7}}))),
            Exchange::Observe(Ok(passed)),
        ],
    );

    let pending = fixture
        .owner
        .observe_saved_action(&job, &fixture.binding)
        .unwrap();
    assert_eq!(pending.status, "pending");
    assert_eq!(
        pending.checks.len(),
        fixture
            .owner
            .contract
            .plan("detached")
            .unwrap()
            .logical_checks
            .len()
    );
    assert!(pending
        .checks
        .iter()
        .all(|check| check["status"] == "pending"
            && check["action_id"] == ACTION
            && check["queue_id"] == 7));

    let completed = fixture
        .owner
        .observe_saved_action(&job, &fixture.binding)
        .unwrap();
    assert_eq!(completed.status, "passed");
    assert!(completed
        .checks
        .iter()
        .all(|check| check["status"] == "success"
            && check["action_id"] == ACTION
            && check["head_sha"] == job["candidate_commit"]
            && check["build_number"] == 13));
    assert_eq!(std::fs::read(&journal).unwrap(), initial);
    assert!(!fixture.path("cancel-intent.json").exists());
    assert!(fixture.exchanges.lock().unwrap().is_empty());
    assert!(fixture.trace.lock().unwrap().bindings.is_empty());
    assert_eq!(*pr_reads.lock().unwrap(), 2);
}

#[test]
fn hosted_observation_denies_candidate_drift_and_cancels_a_confirmed_inactive_source() {
    for active in [true, false] {
        let mut fixture = Fixture::new();
        let (job, pr_reads) = hosted_job(&mut fixture);
        write_json(&fixture.path("jenkins.json"), &json!({"post_started":true})).unwrap();
        fixture.trace.lock().unwrap().bindings.push_back(json!({
            "active":active,
            "candidate_commit":if active { json!("b".repeat(40)) } else { job["candidate_commit"].clone() },
        }));
        fixture.script([], [Exchange::Observe(Ok(json!({"status":"pending"})))]);
        if !active {
            fixture.script([], [Exchange::Cancel(Ok(confirmation()))]);
        }
        let error = fixture
            .owner
            .observe_saved_action(&job, &fixture.binding)
            .unwrap_err();
        assert_eq!(
            error.code(),
            if active {
                "native_ci_candidate_changed"
            } else {
                "native_ci_source_inactive"
            }
        );
        assert_eq!(fixture.path("cancel-intent.json").exists(), !active);
        if !active {
            assert_eq!(fixture.read("cancel-observation.json"), confirmation());
        }
        assert_eq!(*pr_reads.lock().unwrap(), 0);
        assert!(fixture.exchanges.lock().unwrap().is_empty());
        assert!(fixture.trace.lock().unwrap().bindings.is_empty());
    }
}
