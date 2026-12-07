use super::*;
use crate::worker::review_candidate::sha1_hex;
use crate::worker::review_ports::{
    BranchReservationData, SnapshotFileData, SourceIntegrationConflict,
};

const FILE: &str = "src/lib.rs";
const CONTENT: &[u8] = b"pub fn result() -> bool { true }\n";

type Trace = Arc<Mutex<Vec<&'static str>>>;

struct LocalSnapshots(Trace);

impl SnapshotPort for LocalSnapshots {
    fn create(&mut self, job: &Value) -> Result<ReviewSnapshot, ReviewError> {
        assert_eq!(job["publication_id"], REVIEW);
        assert_eq!(job["reservation_epoch"], 7);
        self.0.lock().unwrap().push("snapshot");
        Ok(ReviewSnapshot {
            files: vec![SnapshotFileData {
                path: FILE.into(),
                kind: "file".into(),
                data: CONTENT.to_vec(),
                executable: false,
            }],
            workspace_digest: WORKSPACE.into(),
        })
    }
}

struct LocalBranch(Trace);

impl ReviewBranchPort for LocalBranch {
    fn persistent_enabled(&self) -> bool {
        true
    }

    fn acquire(
        &mut self,
        job: &Value,
        review_id: &str,
    ) -> Result<Option<BranchReservationData>, ReviewError> {
        assert_eq!(job["review_id"], review_id);
        self.0.lock().unwrap().push("acquire-branch");
        Ok(Some(BranchReservationData {
            agent_profile: "codex-author".into(),
            branch_name: "feature/codex".into(),
            reservation_epoch: 7,
        }))
    }
}

struct LocalGit {
    trace: Trace,
    target: PathBuf,
    protected_change: bool,
    source_conflict: bool,
}

impl LocalGit {
    fn prepare_invocation(&self, job: &Value, snapshot: &ReviewSnapshot) {
        assert_eq!(job["reservation_epoch"], 7);
        assert_eq!(job["branch_name"], "feature/codex");
        assert_eq!(snapshot.workspace_digest, WORKSPACE);
        assert_eq!(snapshot.files.len(), 1);
        assert_eq!(snapshot.files[0].path, FILE);
        assert_eq!(snapshot.files[0].data, CONTENT);
    }
}

impl ReviewGitPort for LocalGit {
    fn git_bytes(&mut self, repo: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, ReviewError> {
        assert_eq!(repo, Some(self.target.as_path()));
        match args {
            ["rev-parse", "FETCH_HEAD"] => {
                self.trace.lock().unwrap().push("integration-base");
                Ok(format!("{BASE}\n").into_bytes())
            }
            ["ls-tree", "-r", "--full-tree", "-z", HEAD] => {
                self.trace.lock().unwrap().push("read-tree");
                let mut blob = format!("blob {}\0", CONTENT.len()).into_bytes();
                blob.extend_from_slice(CONTENT);
                Ok(format!("100644 blob {}\t{FILE}\0", sha1_hex(&blob)).into_bytes())
            }
            ["diff", "--name-only", "-z", BASE, HEAD] => {
                self.trace.lock().unwrap().push("gate-diff");
                Ok(if self.protected_change {
                    b"Makefile\0".to_vec()
                } else {
                    format!("{FILE}\0").into_bytes()
                })
            }
            _ => panic!("unexpected local Git command: {args:?}"),
        }
    }

    fn verify(&mut self, repo: &Path, head: &str) -> Result<(), ReviewError> {
        assert_eq!(repo, self.target.as_path());
        assert_eq!(head, HEAD);
        self.trace.lock().unwrap().push("verify");
        Ok(())
    }

    fn prepare(
        &mut self,
        job: &Value,
        snapshot: &ReviewSnapshot,
    ) -> Result<(PathBuf, String), ReviewError> {
        self.prepare_invocation(job, snapshot);
        self.trace.lock().unwrap().push("prepare");
        if self.source_conflict {
            return Err(ReviewError::Conflict(SourceIntegrationConflict {
                repository: self.target.clone(),
                candidate_commit: HEAD.into(),
                authored_commit: "cccccccccccccccccccccccccccccccccccccccc".into(),
                integration_base: BASE.into(),
                conflict_paths: vec![FILE.into(), "src/other.rs".into()],
            }));
        }
        Ok((self.target.clone(), HEAD.into()))
    }

    fn prepare_source(
        &mut self,
        job: &Value,
        snapshot: &ReviewSnapshot,
    ) -> Result<(PathBuf, String), ReviewError> {
        self.prepare_invocation(job, snapshot);
        self.trace.lock().unwrap().push("prepare-source");
        Ok((self.target.clone(), HEAD.into()))
    }
}

struct LocalChecks {
    trace: Trace,
    report: Option<VerificationReportData>,
    quiesce_error: Option<ReviewError>,
}

impl ChecksPort for LocalChecks {
    fn quiesce(&mut self, job: &Value) -> Result<(), ReviewError> {
        assert_eq!(job["reservation_epoch"], 7);
        assert_eq!(job["publication_id"], REVIEW);
        self.trace.lock().unwrap().push("quiesce");
        self.quiesce_error.take().map_or(Ok(()), Err)
    }

    fn run(
        &mut self,
        job: &Value,
        repo: &Path,
        lost: &AtomicBool,
    ) -> Result<VerificationReportData, VerificationFailure> {
        assert!(!lost.load(Ordering::SeqCst));
        assert!(repo.join(FILE).is_file());
        assert_eq!(job["candidate_commit"], HEAD);
        assert_eq!(job["integration_base"], BASE);
        assert_eq!(job["reservation_epoch"], 7);
        assert_eq!(job["branch_name"], "feature/codex");
        assert_eq!(job["gate_manifest_sha256"].as_str().unwrap().len(), 64);
        self.trace.lock().unwrap().push("run");
        let report = self.report.take().expect("checks must run only once");
        if report.checks_passed {
            Ok(report)
        } else {
            Err(VerificationFailure {
                report: Box::new(report),
            })
        }
    }
}

#[derive(Default)]
struct LocalControls {
    protected_change: bool,
    source_conflict: bool,
    branch_first: bool,
    report: Option<VerificationReportData>,
    quiesce_error: Option<ReviewError>,
}

fn worker(f: &Fixture, controls: LocalControls) -> (ReviewWorker, Trace) {
    let trace = Trace::default();
    std::fs::create_dir_all(f.git.target.join("src")).unwrap();
    std::fs::write(f.git.target.join(FILE), CONTENT).unwrap();
    let mut config = f.config.clone();
    if controls.branch_first {
        config.native_delivery_mode = "branch-first-v1".into();
    }
    let worker = ReviewWorker::new(
        config,
        Arc::new(Store {
            effects: f.effects.clone(),
            fail_first_finish: false,
        }),
        Box::new(LocalSnapshots(trace.clone())),
        Box::new(LocalGit {
            trace: trace.clone(),
            target: f.git.target.clone(),
            protected_change: controls.protected_change,
            source_conflict: controls.source_conflict,
        }),
        Box::new(LocalChecks {
            trace: trace.clone(),
            report: controls.report,
            quiesce_error: controls.quiesce_error,
        }),
        f.candidates(),
        None,
        None,
        None,
        Some(Box::new(LocalBranch(trace.clone()))),
        f.stop.clone(),
    );
    (worker, trace)
}

fn local_job() -> Value {
    let mut job = hosted_job();
    job["phase"] = json!("local");
    job["source_review_id"] = Value::Null;
    job["candidate_commit"] = Value::Null;
    job["retry_policy"] = json!("event-v1");
    job["retry_events"] = json!([]);
    job
}

fn checks(passed: bool, cleanup: bool) -> VerificationReportData {
    let findings = if passed {
        vec![]
    } else {
        vec![json!({
            "finding_id":"fixture-build-failure",
            "category":"source","check_id":"cargo","diagnostic_code":"E0308",
            "path":FILE,"summary":"Compile output reported a type mismatch"
        })]
    };
    VerificationReportData {
        checks_passed: passed,
        category: if passed { "pass" } else { "source" }.into(),
        code: if passed {
            "passed"
        } else {
            "verification_failed"
        }
        .into(),
        summary: "Recorded fixture check".into(),
        toolchain: "Rust fixture".into(),
        checks: vec![json!({"check_id":"cargo","status":if passed { "passed" } else { "failed" }})],
        findings,
        evidence_digest: DIGEST.into(),
        cleanup_confirmed: cleanup,
        retry_observation: None,
    }
}

#[test]
fn local_pass_records_candidate_and_admits_only_unchanged_gate_credit() {
    for (protected_change, branch_first) in [(false, true), (true, false)] {
        let f = Fixture::new(true);
        let (mut worker, trace) = worker(
            &f,
            LocalControls {
                protected_change,
                branch_first,
                report: Some(checks(true, true)),
                ..Default::default()
            },
        );
        let mut job = local_job();
        job["open_findings"] =
            json!([{"finding_id":"candidate-finding","check_id":"cargo","status":"open"}]);
        worker.process(&job).unwrap();

        let outcome = f.finished();
        assert_eq!(outcome["disposition"], "awaiting_review");
        assert_eq!(outcome["verification"]["checks_passed"], true);
        assert_eq!(outcome["verification"]["cleanup_confirmed"], true);
        assert_eq!(
            outcome["verification"]["gate_changes_require_review"],
            protected_change
        );
        assert_eq!(outcome["verification"]["checks"][0]["head_sha"], HEAD);
        assert_eq!(
            outcome["retry_observation"]["stage_evidence_digest"],
            DIGEST
        );
        assert_eq!(
            outcome["retry_observation"]["passed_kinds"],
            if protected_change {
                json!([])
            } else {
                json!(["verification"])
            }
        );
        assert_eq!(
            outcome["verified_finding_ids"],
            if protected_change {
                json!([])
            } else {
                json!(["candidate-finding"])
            }
        );
        let receipt = f.candidates().read(REVIEW).unwrap();
        assert_eq!(receipt["candidate_commit"], HEAD);
        assert_eq!(receipt["integration_base"], BASE);
        assert_eq!(receipt["checks_passed"], true);
        assert_eq!(receipt["repair_requires_new_workspace"], false);
        assert_eq!(
            receipt["gate_manifest_sha256"],
            outcome["gate_manifest_sha256"]
        );
        assert_eq!(
            *trace.lock().unwrap(),
            [
                "acquire-branch",
                "quiesce",
                "snapshot",
                if branch_first {
                    "prepare-source"
                } else {
                    "prepare"
                },
                "integration-base",
                "read-tree",
                "read-tree",
                "gate-diff",
                "run",
                "verify",
            ]
        );
    }
}

#[test]
fn local_check_status_cannot_publish_a_candidate_receipt_without_cleanup() {
    let f = Fixture::new(true);
    let (mut worker, trace) = worker(
        &f,
        LocalControls {
            report: Some(checks(true, false)),
            ..Default::default()
        },
    );
    worker.process(&local_job()).unwrap();
    let outcome = f.finished();
    assert_eq!(outcome["reason"], "cleanup_unconfirmed");
    assert_eq!(outcome["disposition"], "needs_reconcile");
    assert_eq!(outcome["verification"]["cleanup_confirmed"], false);
    assert_eq!(outcome["retry_observation"]["passed_kinds"], json!([]));
    assert_eq!(trace.lock().unwrap().last(), Some(&"verify"));
    f.assert_prior_only();
}

#[test]
fn local_source_failure_persists_the_report_and_requires_the_owner_when_auto_repair_is_off() {
    for (auto_repair, expected) in [(false, "awaiting_review"), (true, "repair")] {
        let f = Fixture::new(true);
        let (mut worker, _) = worker(
            &f,
            LocalControls {
                report: Some(checks(false, true)),
                ..Default::default()
            },
        );
        let mut job = local_job();
        job["auto_repair"] = json!(auto_repair);
        worker.process(&job).unwrap();
        let outcome = f.finished();
        assert_eq!(outcome["disposition"], expected);
        assert_eq!(
            outcome["reason"],
            if auto_repair {
                "source_repair"
            } else {
                "owner_repair_decision_required"
            }
        );
        assert_eq!(outcome["verification"]["checks"][0]["status"], "failed");
        assert_eq!(outcome["retry_observation"]["failure_kind"], "verification");
        assert_eq!(outcome["findings"][0]["diagnostic_code"], "E0308");
        assert_eq!(outcome["fingerprint"].as_str().unwrap().len(), 64);
        assert_eq!(f.candidates().read(REVIEW).unwrap()["checks_passed"], false);
    }
}

#[test]
fn source_conflict_records_private_repair_evidence_before_ci() {
    let f = Fixture::new(true);
    let (mut worker, trace) = worker(
        &f,
        LocalControls {
            source_conflict: true,
            ..Default::default()
        },
    );
    let mut job = local_job();
    job["auto_repair"] = json!(true);
    worker.process(&job).unwrap();

    let outcome = f.finished();
    assert_eq!(outcome["disposition"], "repair");
    assert_eq!(outcome["reason"], "main_merge_conflict");
    assert_eq!(outcome["verification"]["checks"], json!([]));
    assert_eq!(
        outcome["verification"]["repair_requires_new_workspace"],
        true
    );
    assert_eq!(outcome["retry_observation"]["failure_kind"], "merge");
    assert_eq!(outcome["retry_observation"]["phase_id"], "main-integration");
    assert_eq!(outcome["findings"][0]["path"], FILE);
    let receipt = f.candidates().read(REVIEW).unwrap();
    assert_eq!(receipt["checks_passed"], false);
    assert_eq!(
        receipt["source_integration"]["conflict_paths"],
        json!([FILE, "src/other.rs"])
    );
    assert_eq!(receipt["source_integration"]["current_main"], BASE);
    assert_eq!(
        *trace.lock().unwrap(),
        [
            "acquire-branch",
            "quiesce",
            "snapshot",
            "prepare",
            "verify",
            "read-tree"
        ]
    );
}

#[test]
fn an_unstopped_local_scope_blocks_snapshot_and_preserves_the_prior_receipt() {
    let f = Fixture::new(true);
    let (mut worker, trace) = worker(
        &f,
        LocalControls {
            quiesce_error: Some(ReviewError::code("prior_verification_scope_unstopped")),
            ..Default::default()
        },
    );
    worker.process(&local_job()).unwrap();
    let outcome = f.finished();
    assert_eq!(outcome["disposition"], "needs_reconcile");
    assert_eq!(outcome["reason"], "prior_verification_scope_unstopped");
    assert_eq!(outcome["verification"]["failure_stage"], "quiesce");
    assert_eq!(outcome["verification"]["cleanup_confirmed"], false);
    assert_eq!(*trace.lock().unwrap(), ["acquire-branch", "quiesce"]);
    f.assert_prior_only();
}

#[test]
fn protected_gate_change_and_open_findings_repair_decisions_cover_local_branches() {
    // Protected gate change sets repair_requires_new_workspace and failure kind.
    let f1 = Fixture::new(true);
    let (mut w1, _) = worker(
        &f1,
        LocalControls {
            protected_change: true,
            report: Some(checks(true, true)),
            ..Default::default()
        },
    );
    let mut job1 = local_job();
    job1["auto_repair"] = json!(true);
    w1.process(&job1).unwrap();
    let out1 = f1.finished();
    assert_eq!(out1["disposition"], "awaiting_review");
    assert_eq!(out1["verification"]["gate_changes_require_review"], true);

    // Open finding resolved by passing check triggers verified finding repair path.
    let f2 = Fixture::new(true);
    let (mut w2, _) = worker(
        &f2,
        LocalControls {
            report: Some(checks(true, true)),
            ..Default::default()
        },
    );
    let mut job2 = local_job();
    job2["open_findings"] = json!([
        {"finding_id": "f-1", "check_id": "cargo", "status": "open"},
        {"finding_id": "f-2", "check_id": "other", "status": "resolved"}
    ]);
    w2.process(&job2).unwrap();
    let out2 = f2.finished();
    assert_eq!(out2["disposition"], "awaiting_review");
}
