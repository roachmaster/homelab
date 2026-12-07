use super::*;
use crate::worker::review_ports::{
    HostedReportData, ReviewSnapshot, StoreFailure, VerificationFailure, VerificationReportData,
};
use std::sync::Mutex;

const SOURCE: &str = "11111111-1111-4111-8111-111111111111";
const REVIEW: &str = "22222222-2222-4222-8222-222222222222";
const TASK: &str = "33333333-3333-4333-8333-333333333333";
const ATTEMPT: &str = "44444444-4444-4444-8444-444444444444";
const TOKEN: &str = "55555555-5555-4555-8555-555555555555";
const PUBLICATION: &str = "66666666-6666-4666-8666-666666666666";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const DIGEST: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const GATE: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const WORKSPACE: &str = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";

#[derive(Default)]
struct Effects {
    hosted: Vec<Value>,
    finishes: Vec<(Value, Value)>,
    verified: Vec<PathBuf>,
    read_commands: Vec<Vec<String>>,
}

struct Store {
    effects: Arc<Mutex<Effects>>,
    fail_first_finish: bool,
}

impl ReviewStorePort for Store {
    fn review_finish(&self, job: &Value, outcome: &Value) -> Result<Value, StoreFailure> {
        let mut effects = self.effects.lock().unwrap();
        assert_eq!(job["lease_token"], TOKEN);
        effects.finishes.push((job.clone(), outcome.clone()));
        if self.fail_first_finish && effects.finishes.len() == 1 {
            return Err(StoreFailure {
                connection_class: true,
                message: "fixture disconnected after recording receipt".into(),
            });
        }
        Ok(json!({"status": "recorded"}))
    }

    fn review_renew(&self, job: &Value) -> Result<bool, StoreFailure> {
        assert_eq!(job["review_id"], REVIEW);
        assert_eq!(job["lease_token"], TOKEN);
        Ok(true)
    }
}

#[derive(Clone)]
struct Git {
    effects: Arc<Mutex<Effects>>,
    canonical: PathBuf,
    source: PathBuf,
    target: PathBuf,
}

impl ReviewGitPort for Git {
    fn git_bytes(&mut self, repo: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, ReviewError> {
        self.effects
            .lock()
            .unwrap()
            .read_commands
            .push(args.iter().map(|x| (*x).into()).collect());
        if repo == Some(self.canonical.as_path())
            && args == ["rev-parse", "--verify", &format!("{HEAD}^{{commit}}")]
        {
            return Ok(format!("{HEAD}\n").into_bytes());
        }
        assert_eq!(repo, Some(self.target.as_path()));
        assert_eq!(args, ["ls-tree", "-r", "--full-tree", "-z", HEAD]);
        Ok(format!("100644 blob {BASE}\tMakefile\0").into_bytes())
    }

    fn verify(&mut self, repo: &Path, head: &str) -> Result<(), ReviewError> {
        assert!(repo == self.source || repo == self.target);
        assert_eq!(head, HEAD);
        assert!(repo.is_dir());
        self.effects
            .lock()
            .unwrap()
            .verified
            .push(repo.to_path_buf());
        Ok(())
    }

    fn prepare(&mut self, _: &Value, _: &ReviewSnapshot) -> Result<(PathBuf, String), ReviewError> {
        panic!("review observations cannot prepare new source");
    }

    fn prepare_source(
        &mut self,
        _: &Value,
        _: &ReviewSnapshot,
    ) -> Result<(PathBuf, String), ReviewError> {
        panic!("review observations cannot prepare new source");
    }
}

struct ForbiddenPorts;

impl SnapshotPort for ForbiddenPorts {
    fn create(&mut self, _: &Value) -> Result<ReviewSnapshot, ReviewError> {
        panic!("remote review cannot snapshot an author workspace");
    }
}

impl ChecksPort for ForbiddenPorts {
    fn quiesce(&mut self, _: &Value) -> Result<(), ReviewError> {
        panic!("remote review cannot stop a local check");
    }

    fn run(
        &mut self,
        _: &Value,
        _: &Path,
        _: &AtomicBool,
    ) -> Result<VerificationReportData, VerificationFailure> {
        panic!("remote review cannot run a local check");
    }
}

struct Hosted {
    effects: Arc<Mutex<Effects>>,
    report: Option<Result<HostedReportData, ReviewError>>,
    request_stop: Option<Arc<AtomicBool>>,
}

impl HostedChecksPort for Hosted {
    fn observe(&mut self, job: &Value) -> Result<HostedReportData, ReviewError> {
        assert_eq!(job["phase"], "hosted");
        assert_eq!(job["candidate_commit"], HEAD);
        self.effects.lock().unwrap().hosted.push(job.clone());
        if let Some(stop) = &self.request_stop {
            stop.store(true, Ordering::SeqCst);
        }
        self.report
            .take()
            .expect("unexpected second hosted request")
    }
}

struct Fixture {
    root: PathBuf,
    config: ReviewConfig,
    effects: Arc<Mutex<Effects>>,
    git: Git,
    stop: Arc<AtomicBool>,
}

impl Fixture {
    fn new(prior_passed: bool) -> Self {
        let root =
            std::env::temp_dir().join(format!("forge-review-remote-{}", uuid::Uuid::new_v4()));
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let canonical = root.join("canonical");
        let source = root.join(SOURCE).join("repository");
        let target = root.join(REVIEW).join("repository");
        for path in [&canonical, &source, &target] {
            std::fs::create_dir_all(path).unwrap();
        }
        let config = ReviewConfig::new(
            BTreeSet::from(["homelab".into()]),
            vec![json!([".github/workflows/ci.yml", "CI", "cargo"])],
            json!([]),
            root.clone(),
            BTreeMap::from([("homelab".into(), canonical.clone())]),
        );
        let effects = Arc::new(Mutex::new(Effects::default()));
        let git = Git {
            effects: effects.clone(),
            canonical,
            source,
            target,
        };
        let fixture = Self {
            root,
            config,
            effects,
            git,
            stop: Arc::default(),
        };
        fixture.candidates().record(&json!({"review_id":SOURCE}), &json!({
            "review_id":SOURCE, "task_id":TASK, "attempt_id":ATTEMPT, "candidate_commit":HEAD,
            "workspace_digest":WORKSPACE, "checks_passed":prior_passed, "gate_manifest_sha256":GATE,
            "candidate_workspace_digest":DIGEST, "integration_base":BASE,
            "repair_requires_new_workspace":false
        })).unwrap();
        fixture
    }

    fn candidates(&self) -> ReviewedCandidateProvider {
        ReviewedCandidateProvider::new(
            self.root.clone(),
            self.config.checks.clone(),
            self.config.required_hosted_checks.clone(),
            self.config.jenkins_verification_profile.clone(),
            self.config.projects.clone(),
            Box::new(self.git.clone()),
            None,
        )
    }

    fn worker(
        &self,
        report: Option<Result<HostedReportData, ReviewError>>,
        stop_on_observation: bool,
        fail_first_finish: bool,
    ) -> ReviewWorker {
        let hosted = report.map(|result| {
            Box::new(Hosted {
                effects: self.effects.clone(),
                report: Some(result),
                request_stop: stop_on_observation.then(|| self.stop.clone()),
            }) as Box<dyn HostedChecksPort>
        });
        ReviewWorker::new(
            self.config.clone(),
            Arc::new(Store {
                effects: self.effects.clone(),
                fail_first_finish,
            }),
            Box::new(ForbiddenPorts),
            Box::new(self.git.clone()),
            Box::new(ForbiddenPorts),
            self.candidates(),
            hosted,
            None,
            None,
            None,
            self.stop.clone(),
        )
    }

    fn finished(&self) -> Value {
        let effects = self.effects.lock().unwrap();
        assert_eq!(effects.finishes.len(), 1);
        effects.finishes[0].1.clone()
    }

    fn assert_prior_only(&self) {
        assert_eq!(self.candidates().read(SOURCE).unwrap()["review_id"], SOURCE);
        assert!(!self
            .git
            .target
            .parent()
            .unwrap()
            .join("review.json")
            .exists());
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn hosted_job() -> Value {
    json!({
        "review_id":REVIEW, "task_id":TASK, "attempt_id":ATTEMPT, "lease_token":TOKEN,
        "source_review_id":SOURCE, "source_publication_id":PUBLICATION, "target_publication_id":PUBLICATION,
        "phase":"hosted", "project_alias":"homelab", "direct_implementation":true,
        "workspace_digest":WORKSPACE, "parent_result_sha256":DIGEST, "candidate_commit":HEAD,
        "base_revision":BASE, "gate_manifest_sha256":GATE, "hosted_deadline_at":"2099-12-03T00:00:00Z",
        "auto_repair":false,
        "policy":{
            "version":"forge-repair-v1","max_rounds":3,"max_stagnant_rounds":1,
            "max_infrastructure_retries":2,"required_hosted_checks":["cargo"]
        }
    })
}

fn report(status: &str, checks: Vec<Value>, findings: Vec<Value>) -> HostedReportData {
    HostedReportData {
        status: status.into(),
        checks,
        findings,
        summary: "Fixture hosted evidence".into(),
        toolchain: "Rust fixture".into(),
    }
}

#[test]
fn hosted_pending_preserves_the_bound_receipt_without_recording_pass_credit() {
    let f = Fixture::new(true);
    let row = json!({"name":"cargo","status":"pending","head_sha":HEAD});
    let mut worker = f.worker(
        Some(Ok(report("pending", vec![row.clone()], vec![]))),
        false,
        false,
    );
    let job = hosted_job();
    worker.process(&job).unwrap();
    let outcome = f.finished();
    assert_eq!(outcome["disposition"], "awaiting_review");
    assert_eq!(outcome["reason"], "hosted_pending");
    assert_eq!(outcome["candidate_commit"], HEAD);
    assert_eq!(outcome["gate_manifest_sha256"], GATE);
    assert_eq!(outcome["verification"]["checks_passed"], false);
    assert_eq!(outcome["verification"]["checks"], json!([row]));
    assert_eq!(
        outcome["verification"]["candidate_workspace_digest"],
        DIGEST
    );
    assert_eq!(outcome["verification"]["integration_base"], BASE);
    assert_eq!(f.candidates().read(REVIEW).unwrap()["review_id"], REVIEW);
    assert_eq!(f.candidates().read(SOURCE).unwrap()["review_id"], SOURCE);
    let effects = f.effects.lock().unwrap();
    assert_eq!(effects.hosted, [job]);
    assert_eq!(
        effects.verified,
        [
            f.git.source.clone(),
            f.git.target.clone(),
            f.git.target.clone()
        ]
    );
    assert!(effects.read_commands.is_empty());
}

#[test]
fn hosted_pass_attests_only_open_findings_with_exact_success_and_replays_one_finish() {
    let f = Fixture::new(true);
    let mut job = hosted_job();
    job["open_findings"] = json!([
        {"finding_id":"confirmed","check_id":"cargo","status":"open"},
        {"finding_id":"closed","check_id":"cargo","status":"verified"},
        {"finding_id":"wrong-head","check_id":"artifact"},
        {"finding_id":"not-green","check_id":"lint"}
    ]);
    let mut worker = f.worker(
        Some(Ok(report(
            "passed",
            vec![
                json!({"name":"cargo","status":"success","head_sha":HEAD}),
                json!({"name":"artifact","status":"success","head_sha":BASE}),
                json!({"name":"lint","status":"pending","head_sha":HEAD}),
            ],
            vec![],
        ))),
        false,
        true,
    );
    worker.process(&job).unwrap();
    let effects = f.effects.lock().unwrap();
    assert_eq!(effects.hosted, [job.clone()]);
    assert_eq!(effects.finishes.len(), 2);
    assert_eq!(effects.finishes[0], effects.finishes[1]);
    assert_eq!(effects.finishes[0].0, job);
    let outcome = &effects.finishes[0].1;
    assert_eq!(outcome["disposition"], "awaiting_review");
    assert_eq!(outcome["reason"], "checks_passed");
    assert_eq!(outcome["verification"]["checks_passed"], true);
    assert_eq!(outcome["verified_finding_ids"], json!(["confirmed"]));
}

#[test]
fn hosted_failure_preserves_evidence_and_respects_owner_repair_admission() {
    for (auto, disposition, reason) in [
        (false, "awaiting_review", "owner_repair_decision_required"),
        (true, "repair", "source_repair"),
    ] {
        let f = Fixture::new(true);
        let mut job = hosted_job();
        job["auto_repair"] = json!(auto);
        let finding = json!({
            "finding_id":"build-failure","category":"source","check_id":"cargo",
            "diagnostic_code":"E0308","path":"src/lib.rs","summary":"Expected a different type"
        });
        let mut worker = f.worker(
            Some(Ok(report("failed", vec![], vec![finding.clone()]))),
            false,
            false,
        );
        worker.process(&job).unwrap();
        let outcome = f.finished();
        assert_eq!(outcome["reason"], reason);
        assert_eq!(outcome["disposition"], disposition);
        assert_eq!(outcome["findings"], json!([finding]));
        assert_eq!(outcome["verification"]["checks_passed"], false);
        assert_eq!(outcome["fingerprint"].as_str().unwrap().len(), 64);
        assert_eq!(f.effects.lock().unwrap().hosted, [job]);
    }
}

#[test]
fn hosted_expiry_and_prior_verification_changes_refuse_new_observation() {
    for (prior_passed, expired, wrong_gate, expected) in [
        (true, true, false, "hosted_wait_exhausted"),
        (false, false, false, "hosted_review_source_changed"),
        (true, false, true, "hosted_review_source_changed"),
    ] {
        let f = Fixture::new(prior_passed);
        let mut job = hosted_job();
        if expired {
            job["hosted_deadline_at"] = json!("2000-01-01T00:00:00Z");
        }
        if wrong_gate {
            job["gate_manifest_sha256"] = json!(DIGEST);
        }
        let mut worker = f.worker(
            Some(Err(ReviewError::code("unexpected_hosted_observation"))),
            false,
            false,
        );
        worker.process(&job).unwrap();
        let outcome = f.finished();
        assert_eq!(outcome["reason"], expected);
        assert_eq!(outcome["disposition"], "handoff");
        assert_eq!(outcome["verification"]["checks_passed"], false);
        assert!(f.effects.lock().unwrap().hosted.is_empty());
        if expired {
            assert_eq!(
                f.candidates().read(REVIEW).unwrap()["gate_manifest_sha256"],
                GATE
            );
        } else {
            f.assert_prior_only();
        }
    }
}

#[test]
fn hosted_transport_error_blocks_and_lost_lease_cannot_finalize_an_observation() {
    let f = Fixture::new(true);
    let mut worker = f.worker(
        Some(Err(ReviewError::code("hosted_transport_interrupted"))),
        false,
        false,
    );
    let job = hosted_job();
    worker.process(&job).unwrap();
    assert_eq!(f.finished()["reason"], "hosted_transport_interrupted");
    f.assert_prior_only();

    let lost = Fixture::new(true);
    let mut worker = lost.worker(Some(Ok(report("passed", vec![], vec![]))), true, false);
    worker.process(&job).unwrap();
    assert_eq!(lost.effects.lock().unwrap().hosted, [job]);
    assert!(lost.effects.lock().unwrap().finishes.is_empty());
    lost.assert_prior_only();
}

#[test]
fn owner_source_import_freezes_the_selected_candidate_without_passing_checks() {
    let f = Fixture::new(true);
    std::fs::write(f.git.target.join("Makefile"), "reviewed source").unwrap();
    let mut job = hosted_job();
    job["phase"] = json!("source");
    job["direct_implementation"] = json!(false);
    job["owner_source_authorized"] = json!(true);
    job["summary"] = json!("Owner confirmed the intended repair scope");
    let mut worker = f.worker(None, false, false);
    worker.process(&job).unwrap();
    let outcome = f.finished();
    assert_eq!(outcome["disposition"], "repair");
    assert_eq!(outcome["reason"], "owner_requested_source_repair");
    assert_eq!(outcome["candidate_commit"], HEAD);
    assert_eq!(outcome["summary"], job["summary"]);
    assert_eq!(outcome["verification"]["source_import"], true);
    assert_eq!(outcome["verification"]["checks_passed"], false);
    assert_eq!(
        outcome["verification"]["repair_requires_new_workspace"],
        true
    );
    assert_eq!(outcome["findings"][0]["finding_id"], "owner-repair-request");
    let recorded = f.candidates().read(REVIEW).unwrap();
    assert_eq!(recorded["candidate_commit"], HEAD);
    assert_eq!(recorded["integration_base"], HEAD);
    assert_eq!(
        recorded["gate_manifest_sha256"],
        outcome["gate_manifest_sha256"]
    );
    assert_eq!(
        recorded["candidate_workspace_digest"],
        outcome["verification"]["candidate_workspace_digest"]
    );
    let effects = f.effects.lock().unwrap();
    assert!(effects.hosted.is_empty());
    assert_eq!(
        effects.read_commands,
        [
            vec![
                "rev-parse".to_string(),
                "--verify".into(),
                format!("{HEAD}^{{commit}}")
            ],
            vec![
                "ls-tree".into(),
                "-r".into(),
                "--full-tree".into(),
                "-z".into(),
                HEAD.into()
            ],
        ]
    );
    assert_eq!(
        effects.verified,
        [f.git.target.clone(), f.git.target.clone()]
    );
}

#[path = "local_test.rs"]
mod local;
