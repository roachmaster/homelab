use super::*;
use crate::runner::{InvocationContexts, RunCallbacks};
use crate::types::{CliOutcome, PublishReceipt, ResultManifest};
use crate::workspace::WorkspaceLease;
use serde_json::Value;

fn lease() -> Lease {
    let attempt_id = "22222222-2222-2222-2222-222222222222";
    Lease {
        task_id: "11111111-1111-1111-1111-111111111111".to_string(),
        project_alias: "homelab".to_string(),
        base_revision: "a".repeat(40),
        mode: "implement".to_string(),
        agent_profile: "codex-author".to_string(),
        prompt: "do it".to_string(),
        acceptance_criteria: "done".to_string(),
        recipe: serde_json::json!({"backend": "codex", "model": "gpt-5"}),
        attempt_id: attempt_id.to_string(),
        attempt_token: "33333333-3333-3333-3333-333333333333".to_string(),
        worker_id: "worker-1".to_string(),
        incarnation: "44444444-4444-4444-4444-444444444444".to_string(),
        lease_expires_at: "2026-11-27T17:00:00Z".to_string(),
        deadline_at: "2026-11-27T18:00:00Z".to_string(),
        unit_name: crate::supervisor::unit_name(attempt_id).unwrap(),
        task_kind: "feature".to_string(),
        defect: None,
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: None,
        feedback_id: None,
        feedback_sha256: None,
        repair_source_review_id: None,
        repair_candidate_commit: None,
        scope_plan_decision_id: None,
        parent_task_id: None,
        workflow_id: None,
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: None,
        workflow_feedback_sha256: None,
    }
}

#[test]
fn valid_lease_passes() {
    assert!(validate_lease(&lease()).is_ok());
}

#[test]
fn noncanonical_identity_fails() {
    let mut value = lease();
    value.task_id = "11111111-1111-1111-1111-11111111111A".to_string();
    assert!(validate_lease(&value).is_err());
}

#[test]
fn unbound_feedback_digest_fails() {
    let mut value = lease();
    value.feedback_sha256 = Some("b".repeat(64));
    assert!(validate_lease(&value).is_err());
}

#[test]
fn peer_review_authority_requires_review_mode_and_digest() {
    let mut value = lease();
    value.workflow_id = Some("55555555-5555-5555-5555-555555555555".to_string());
    value.workflow_review_id = Some("66666666-6666-6666-6666-666666666666".to_string());
    assert!(validate_lease(&value).is_err());
    value.mode = "review".to_string();
    value.review_target_sha256 = Some("c".repeat(64));
    assert!(validate_lease(&value).is_ok());
}

#[test]
fn linked_repair_requires_candidate_at_base() {
    let mut value = lease();
    value.parent_task_id = Some("77777777-7777-7777-7777-777777777777".to_string());
    assert!(validate_lease(&value).is_err());
    value.repair_source_review_id = Some("88888888-8888-8888-8888-888888888888".to_string());
    value.feedback_id = Some("99999999-9999-9999-9999-999999999999".to_string());
    value.feedback_sha256 = Some("d".repeat(64));
    value.repair_candidate_commit = Some(value.base_revision.clone());
    assert!(validate_lease(&value).is_ok());
}

#[test]
fn workflow_lineage_requires_its_own_approved_implementation_authority() {
    let mut value = lease();
    value.parent_task_id = Some("77777777-7777-7777-7777-777777777777".into());
    value.workflow_id = Some("55555555-5555-5555-5555-555555555555".into());
    value.mode = "plan".into();
    assert!(validate_lease(&value).is_ok());
    value.mode = "implement".into();
    assert!(validate_lease(&value).is_err());
    value.plan_decision_id = Some("66666666-6666-6666-6666-666666666666".into());
    assert!(validate_lease(&value).is_ok());
    value.plan_decision_id = None;
    value.scope_plan_decision_id = Some("66666666-6666-6666-6666-666666666666".into());
    assert!(validate_lease(&value).is_ok());
    value.parent_task_id = Some(value.task_id.clone());
    assert!(validate_lease(&value).is_err());
    value.parent_task_id = Some("77777777-7777-7777-7777-777777777777".into());
    value.workflow_id = None;
    assert!(validate_lease(&value).is_err());
    value.workflow_id = Some("55555555-5555-5555-5555-555555555555".into());
    value.mode = "review".into();
    assert!(validate_lease(&value).is_err());
    value.mode = "plan".into();
    value.feedback_id = Some("99999999-9999-9999-9999-999999999999".into());
    value.feedback_sha256 = Some("d".repeat(64));
    assert!(validate_lease(&value).is_err());
    value.mode = "implement".into();
    assert!(validate_lease(&value).is_ok());
    value.repair_candidate_commit = Some(value.base_revision.clone());
    assert!(validate_lease(&value).is_err());
}

#[test]
fn approved_plan_drops_only_its_own_legacy_direction() {
    let mut lease = lease();
    lease.plan_decision_id = Some("66666666-6666-6666-6666-666666666666".into());
    lease.resume_attempt_id = Some("77777777-7777-7777-7777-777777777777".into());
    let mut context = crate::contexts::ReviewContext {
        content: vec![],
        sha256: String::new(),
        feedback_id: None,
        finding_ids: vec![],
        legacy_resume_note: "Plan only".into(),
        build: None,
        author_handoff: None,
    };
    let plan = serde_json::json!({"decision_id":lease.plan_decision_id,"decision":"resume","plan_attempt_id":lease.resume_attempt_id});
    assert!(crate::contexts::current_phase_context(&lease, Some(&context), Some(&plan)).is_none());
    assert!(crate::contexts::current_phase_context(&lease, Some(&context), None).is_some());
    for key in ["decision_id", "decision", "plan_attempt_id"] {
        let mut changed = plan.clone();
        changed[key] = serde_json::json!("other");
        assert!(
            crate::contexts::current_phase_context(&lease, Some(&context), Some(&changed))
                .is_some()
        );
    }
    lease.mode = "plan".into();
    assert!(crate::contexts::current_phase_context(&lease, Some(&context), Some(&plan)).is_some());
    lease.mode = "implement".into();
    context.feedback_id = Some("88888888-8888-8888-8888-888888888888".into());
    assert!(crate::contexts::current_phase_context(&lease, Some(&context), Some(&plan)).is_some());
    context.feedback_id = None;
    lease.resume_attempt_id = Some("99999999-9999-9999-9999-999999999999".into());
    assert!(crate::contexts::current_phase_context(&lease, Some(&context), Some(&plan)).is_some());
}

#[test]
fn wrong_unit_name_fails() {
    let mut value = lease();
    value.unit_name = "forge-coding-00000000000000000000000000000000".to_string();
    assert!(validate_lease(&value).is_err());
}

#[test]
fn iso_epoch_parses_postgres_shapes() {
    assert_eq!(parse_iso_epoch("1970-01-01T00:00:00Z"), Some(0.0));
    assert_eq!(parse_iso_epoch("1970-01-01T01:00:00+01:00"), Some(0.0));
    assert_eq!(parse_iso_epoch("1970-01-02 00:00:00.5"), Some(86400.5));
    assert_eq!(parse_iso_epoch("not a date"), None);
}

#[test]
fn stop_cause_downgrades_unproven_scope_stop() {
    let proof = StopProof {
        unit_name: "forge-coding-x".to_string(),
        scope_stopped: false,
        source: "test".to_string(),
        checked_at: String::new(),
    };
    assert_eq!(stop_cause("scope_stopped", &proof), "interrupted");
    assert_eq!(stop_cause("deadline_exceeded", &proof), "deadline_exceeded");
}

#[test]
fn i1a_workspace_needs_reconcile_records_scope_stopped_without_running_or_publishing() {
    workspace_refusal(false);
}

#[test]
fn supervisor_stop_error_still_releases_the_renewal_store() {
    workspace_refusal(true);
}

fn workspace_refusal(stop_fails: bool) {
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct SpyStoreState {
        recorded_stops: Vec<(String, String, bool, String)>,
        publish_calls: usize,
    }

    struct SpyWorkerStore {
        state: Arc<Mutex<SpyStoreState>>,
        drop_signal: Option<StopFlag>,
    }

    impl Drop for SpyWorkerStore {
        fn drop(&mut self) {
            if let Some(signal) = &self.drop_signal {
                signal.set();
            }
        }
    }

    impl WorkerStorePort for SpyWorkerStore {
        fn advertise(
            &mut self,
            _worker_id: &str,
            _incarnation: &str,
            _projects: &[AdvertisedProject],
            _profiles: &[crate::types::AdvertisedProfile],
            _policy_digest: &str,
        ) -> Result<(), WorkerError> {
            Ok(())
        }

        fn claim(
            &mut self,
            _worker_id: &str,
            _incarnation: &str,
            _allowed_profiles: &[String],
        ) -> Result<Option<Lease>, WorkerError> {
            Ok(None)
        }

        fn renew(&mut self, _lease: &Lease) -> Result<bool, WorkerError> {
            Ok(true)
        }

        fn renew_status(
            &mut self,
            _lease: &Lease,
            _progress_signal: Option<&str>,
        ) -> Result<RenewStatus, WorkerError> {
            Ok(RenewStatus::Renewed)
        }

        fn renew_deadline(
            &mut self,
            _lease: &Lease,
            _progress_signal: Option<&str>,
        ) -> Result<Option<crate::types::RenewDeadline>, WorkerError> {
            Ok(None)
        }

        fn checkpoint(&mut self, _lease: &Lease, _summary: &str) -> Result<(), WorkerError> {
            Ok(())
        }

        fn report_progress(
            &mut self,
            _lease: &Lease,
            _sequence: i32,
            _kind: &str,
            _summary: &str,
        ) -> Result<(), WorkerError> {
            Ok(())
        }

        fn append_result(
            &mut self,
            _lease: &Lease,
            _index: i32,
            _content: &str,
        ) -> Result<(), WorkerError> {
            Ok(())
        }

        fn publish(
            &mut self,
            _lease: &Lease,
            _outcome: &str,
            _manifest: Option<&ResultManifest>,
            _usage: Option<Value>,
            _summary: &str,
            _stop_proof: &StopProof,
            _failure_cause: Option<&str>,
        ) -> Result<Option<PublishReceipt>, WorkerError> {
            lock(&self.state).publish_calls += 1;
            Ok(None)
        }

        fn record_stop(
            &mut self,
            lease: &Lease,
            stop_proof: &StopProof,
            summary: &str,
            cause: &str,
        ) -> Result<(), WorkerError> {
            lock(&self.state).recorded_stops.push((
                lease.attempt_id.clone(),
                cause.to_string(),
                stop_proof.scope_stopped,
                summary.to_string(),
            ));
            Ok(())
        }

        fn cancellation_requested(&mut self, _lease: &Lease) -> Result<bool, WorkerError> {
            Ok(false)
        }

        fn queue_review(
            &mut self,
            _lease: &Lease,
            _reconciliation_receipt_id: &str,
        ) -> Result<Option<String>, WorkerError> {
            Ok(None)
        }
    }

    struct StubContexts;

    impl ExecutionContextPort for StubContexts {
        fn read_plan(&mut self, _lease: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }

        fn read_feedback(&mut self, _lease: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }

        fn read_workflow_feedback(&mut self, _lease: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }

        fn read_review_target(&mut self, _lease: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }

        fn read_external_review_context(
            &mut self,
            _lease: &Lease,
        ) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }

        fn read_native_delivery_context(
            &mut self,
            _lease: &Lease,
        ) -> Result<Option<crate::types::NativeDeliveryContext>, WorkerError> {
            Ok(None)
        }

        fn project_revisions(&mut self) -> Result<Vec<(String, String)>, WorkerError> {
            Ok(Vec::new())
        }
    }

    struct StubReconciler;

    impl ReconcilerPort for StubReconciler {
        fn expire_leases(&mut self) -> Result<i32, WorkerError> {
            Ok(0)
        }

        fn pending_reconciliations(
            &mut self,
            _limit: i32,
        ) -> Result<Vec<RecoveryLease>, WorkerError> {
            Ok(Vec::new())
        }

        fn reconcile(
            &mut self,
            _lease: &RecoveryLease,
            _workspace_digest: &str,
            _stop_proof: &StopProof,
        ) -> Result<String, WorkerError> {
            Ok(String::new())
        }

        fn post_merge_available(&mut self, _owner: &str) -> Result<bool, WorkerError> {
            Ok(false)
        }
    }

    struct SpySupervisor {
        stops: Arc<Mutex<Vec<String>>>,
        stop_fails: bool,
    }

    impl SupervisorPort for SpySupervisor {
        fn enforces_coding_sandbox(&self) -> bool {
            false
        }

        fn argv(
            &mut self,
            _lease: &Lease,
            _invocation: &crate::types::Invocation,
        ) -> Result<Vec<String>, WorkerError> {
            Ok(Vec::new())
        }

        fn proof(&mut self, unit_name: &str) -> Result<StopProof, WorkerError> {
            Ok(StopProof {
                unit_name: unit_name.to_string(),
                scope_stopped: true,
                source: "test-supervisor".to_string(),
                checked_at: "2026-11-29T00:00:00Z".to_string(),
            })
        }

        fn stop(&mut self, unit_name: &str) -> Result<StopProof, WorkerError> {
            lock(&self.stops).push(unit_name.to_string());
            if self.stop_fails {
                return Err(WorkerError::protocol("test stop failed"));
            }
            self.proof(unit_name)
        }
    }

    struct FailingWorkspace;

    impl WorkspacePort for FailingWorkspace {
        fn prepare(&mut self) -> Result<(), WorkerError> {
            Ok(())
        }

        fn projects(&mut self) -> Vec<(String, Option<String>)> {
            Vec::new()
        }

        fn acquire(&mut self, _lease: &Lease) -> Result<WorkspaceLease, WorkerError> {
            Err(WorkerError::execution(
                "needs_reconcile",
                "The workspace changed after its reconciliation receipt.",
            ))
        }

        fn inspect(&mut self, _lease: &RecoveryLease) -> Result<WorkspaceLease, WorkerError> {
            Err(WorkerError::execution(
                "needs_reconcile",
                "unexpected inspect call",
            ))
        }

        fn release(&mut self, _workspace: &WorkspaceLease) -> Result<(), WorkerError> {
            Ok(())
        }
    }

    struct SpyRunner {
        calls: Arc<AtomicUsize>,
    }

    impl RunnerPort for SpyRunner {
        fn prepare(&mut self) -> Result<(), WorkerError> {
            Ok(())
        }

        fn run(
            &mut self,
            _lease: &Lease,
            _workspace: &WorkspaceLease,
            _callbacks: RunCallbacks,
            _stop: &StopFlag,
            _contexts: &InvocationContexts,
        ) -> Result<CliOutcome, WorkerError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(WorkerError::protocol("runner must not be called"))
        }
    }

    let config = crate::config::parse_config(&serde_json::json!({
        "worker_id": "worker-1",
        "owner": "forge",
        "database": {
            "host": "/run/postgresql",
            "port": 5432,
            "name": "forge_agent",
            "user": "forge_coding_worker"
        },
        "account": {
            "user": "forgeqa",
            "uid": 1001,
            "gid": 1001,
            "home": "/tmp/forge-worker-test-home"
        },
        "workspace_root": "/tmp/forge-worker-test-ws",
        "state_root": "/tmp/forge-worker-test-state",
        "projects": {
            "homelab": "/tmp/forge-worker-test-repo"
        },
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "modes": ["plan", "review", "implement"]
            }
        },
        "binaries": {
            "codex": "/usr/local/bin/codex"
        },
        "allow_implement": true
    }))
    .unwrap();

    let store_state = Arc::new(Mutex::new(SpyStoreState::default()));
    let supervisor_stops = Arc::new(Mutex::new(Vec::new()));
    let runner_calls = Arc::new(AtomicUsize::new(0));
    let renew_dropped = StopFlag::new();
    let policy_digest = config.policy_digest();
    let resource_profile = config.resource_profile.clone();
    let cooldowns = crate::boot::memory::NullCooldown::new(&config);

    let mut worker = CodingWorker::new(
        config,
        StoreHandles {
            worker: Box::new(SpyWorkerStore {
                state: Arc::clone(&store_state),
                drop_signal: None,
            }),
            renew: Box::new(SpyWorkerStore {
                state: Arc::clone(&store_state),
                drop_signal: Some(renew_dropped.clone()),
            }),
            progress: Box::new(SpyWorkerStore {
                state: Arc::clone(&store_state),
                drop_signal: None,
            }),
            contexts: Box::new(StubContexts),
            reconciler: Box::new(StubReconciler),
        },
        Box::new(SpyRunner {
            calls: Arc::clone(&runner_calls),
        }),
        Box::new(FailingWorkspace),
        Box::new(SpySupervisor {
            stops: Arc::clone(&supervisor_stops),
            stop_fails,
        }),
        Box::new(crate::boot::memory::FakeGit::returning("")),
        None,
        Box::new(cooldowns),
        None,
        None,
        None,
        None,
        None,
        Arc::new(|| 1_700_000_000.0),
        StopFlag::new(),
    );

    let mut test_lease = lease();
    test_lease.incarnation = worker.incarnation.clone();
    test_lease.resume_workspace_digest = Some("e".repeat(64));
    test_lease.recipe = serde_json::json!({
        "version": 2,
        "backend": "codex",
        "model": "gpt-5",
        "resource_profile": resource_profile,
        "mode": "implement",
        "generation_token_limit": null,
        "policy_digest": policy_digest,
    });

    let err = worker.process(test_lease.clone()).unwrap_err();
    drop(worker);
    assert!(
        renew_dropped.wait_timeout(2.0),
        "renewal retained its store"
    );
    assert_eq!(*lock(&supervisor_stops), vec![test_lease.unit_name.clone()]);
    assert_eq!(runner_calls.load(Ordering::SeqCst), 0);
    if stop_fails {
        assert!(matches!(err, WorkerError::Protocol(ref message) if message == "test stop failed"));
        let recorded = lock(&store_state);
        assert_eq!(recorded.publish_calls, 0);
        assert!(recorded.recorded_stops.is_empty());
        return;
    }
    assert!(
        matches!(err, WorkerError::Execution { ref outcome, .. } if outcome == "needs_reconcile"),
        "expected needs_reconcile error, got {err:?}"
    );
    let recorded = lock(&store_state);
    assert_eq!(recorded.publish_calls, 0);
    assert_eq!(recorded.recorded_stops.len(), 1);
    assert_eq!(recorded.recorded_stops[0].0, test_lease.attempt_id);
    assert_eq!(recorded.recorded_stops[0].1, "scope_stopped");
    assert!(recorded.recorded_stops[0].2);
}

#[test]
fn engine_run_review_publish_attempt_and_spool_result_cover_branches() {
    use crate::boot::memory::NullCooldown;
    use crate::ports_worker::{PeerReviewValidatorPort, VerdictCheckFailure};
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct StubStore {
        append_fail_once: Mutex<bool>,
    }
    impl WorkerStorePort for StubStore {
        fn advertise(
            &mut self,
            _: &str,
            _: &str,
            _: &[AdvertisedProject],
            _: &[crate::types::AdvertisedProfile],
            _: &str,
        ) -> Result<(), WorkerError> {
            Ok(())
        }
        fn claim(&mut self, _: &str, _: &str, _: &[String]) -> Result<Option<Lease>, WorkerError> {
            Ok(None)
        }
        fn renew(&mut self, _: &Lease) -> Result<bool, WorkerError> {
            Ok(true)
        }
        fn renew_status(&mut self, _: &Lease, _: Option<&str>) -> Result<RenewStatus, WorkerError> {
            Ok(RenewStatus::Renewed)
        }
        fn renew_deadline(
            &mut self,
            _: &Lease,
            _: Option<&str>,
        ) -> Result<Option<crate::types::RenewDeadline>, WorkerError> {
            Ok(None)
        }
        fn checkpoint(&mut self, _: &Lease, _: &str) -> Result<(), WorkerError> {
            Ok(())
        }
        fn report_progress(
            &mut self,
            _: &Lease,
            _: i32,
            _: &str,
            _: &str,
        ) -> Result<(), WorkerError> {
            Ok(())
        }
        fn append_result(&mut self, _: &Lease, _: i32, _: &str) -> Result<(), WorkerError> {
            let mut flag = self.append_fail_once.lock().unwrap();
            if *flag {
                *flag = false;
                return Err(WorkerError::store(503, "unavailable", "transient"));
            }
            Ok(())
        }
        fn publish(
            &mut self,
            l: &Lease,
            outcome: &str,
            _: Option<&ResultManifest>,
            _: Option<Value>,
            _: &str,
            _: &StopProof,
            _: Option<&str>,
        ) -> Result<Option<PublishReceipt>, WorkerError> {
            Ok(Some(PublishReceipt {
                task_id: l.task_id.clone(),
                project_alias: l.project_alias.clone(),
                attempt_id: l.attempt_id.clone(),
                outcome: outcome.into(),
                outcome_digest: "a".repeat(64),
                revision: 1,
                status: outcome.into(),
                result: None,
            }))
        }
        fn record_stop(
            &mut self,
            _: &Lease,
            _: &StopProof,
            _: &str,
            _: &str,
        ) -> Result<(), WorkerError> {
            Ok(())
        }
        fn cancellation_requested(&mut self, _: &Lease) -> Result<bool, WorkerError> {
            Ok(false)
        }
        fn queue_review(&mut self, _: &Lease, _: &str) -> Result<Option<String>, WorkerError> {
            Ok(None)
        }
    }
    struct StubCtx;
    impl ExecutionContextPort for StubCtx {
        fn read_plan(&mut self, _: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }
        fn read_feedback(&mut self, _: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }
        fn read_workflow_feedback(&mut self, _: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }
        fn read_review_target(&mut self, _: &Lease) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }
        fn read_external_review_context(
            &mut self,
            _: &Lease,
        ) -> Result<Option<Value>, WorkerError> {
            Ok(None)
        }
        fn read_native_delivery_context(
            &mut self,
            _: &Lease,
        ) -> Result<Option<crate::types::NativeDeliveryContext>, WorkerError> {
            Ok(None)
        }
        fn project_revisions(&mut self) -> Result<Vec<(String, String)>, WorkerError> {
            Ok(Vec::new())
        }
    }
    struct StubRec;
    impl ReconcilerPort for StubRec {
        fn expire_leases(&mut self) -> Result<i32, WorkerError> {
            Ok(0)
        }
        fn pending_reconciliations(&mut self, _: i32) -> Result<Vec<RecoveryLease>, WorkerError> {
            Ok(Vec::new())
        }
        fn reconcile(
            &mut self,
            _: &RecoveryLease,
            _: &str,
            _: &StopProof,
        ) -> Result<String, WorkerError> {
            Ok(String::new())
        }
        fn post_merge_available(&mut self, _: &str) -> Result<bool, WorkerError> {
            Ok(false)
        }
    }
    struct StubSup;
    impl SupervisorPort for StubSup {
        fn enforces_coding_sandbox(&self) -> bool {
            false
        }
        fn argv(
            &mut self,
            _: &Lease,
            _: &crate::types::Invocation,
        ) -> Result<Vec<String>, WorkerError> {
            Ok(Vec::new())
        }
        fn proof(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
            Ok(StopProof {
                unit_name: unit.into(),
                scope_stopped: true,
                source: "s".into(),
                checked_at: "t".into(),
            })
        }
        fn stop(&mut self, unit: &str) -> Result<StopProof, WorkerError> {
            self.proof(unit)
        }
    }
    struct StubWs;
    impl WorkspacePort for StubWs {
        fn prepare(&mut self) -> Result<(), WorkerError> {
            Ok(())
        }
        fn projects(&mut self) -> Vec<(String, Option<String>)> {
            Vec::new()
        }
        fn acquire(&mut self, _: &Lease) -> Result<WorkspaceLease, WorkerError> {
            unreachable!()
        }
        fn inspect(&mut self, _: &RecoveryLease) -> Result<WorkspaceLease, WorkerError> {
            unreachable!()
        }
        fn release(&mut self, _: &WorkspaceLease) -> Result<(), WorkerError> {
            Ok(())
        }
    }
    struct StubRunner {
        calls: Arc<AtomicUsize>,
    }
    impl RunnerPort for StubRunner {
        fn prepare(&mut self) -> Result<(), WorkerError> {
            Ok(())
        }
        fn run(
            &mut self,
            _: &Lease,
            _: &WorkspaceLease,
            _: RunCallbacks,
            _: &StopFlag,
            _: &InvocationContexts,
        ) -> Result<CliOutcome, WorkerError> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(CliOutcome {
                status: "awaiting_review".into(),
                text: format!("verdict-{n}"),
                conversation_id: None,
                usage: None,
                summary: "ok".into(),
                stop_proof: StopProof {
                    unit_name: "u".into(),
                    scope_stopped: true,
                    source: "s".into(),
                    checked_at: "t".into(),
                },
                fresh_session: true,
                quota_diagnostic: None,
            })
        }
    }
    struct StubValidator {
        target_ok: bool,
        pass_after: usize,
    }
    impl PeerReviewValidatorPort for StubValidator {
        fn target_valid(&self, _: &[u8], _: &str) -> bool {
            self.target_ok
        }
        fn check(&self, _: &[u8], _: &str, text: &str) -> Result<(), VerdictCheckFailure> {
            if self.pass_after == 0 || text.contains("verdict-1") {
                Ok(())
            } else {
                Err(VerdictCheckFailure {
                    check: Some("verdict.test".into()),
                })
            }
        }
    }

    let root = std::env::temp_dir().join(format!("fww-engine-{}", uuid::Uuid::new_v4()));
    let _ = std::fs::remove_dir_all(&root);
    let config = crate::config::parse_config(&serde_json::json!({
        "worker_id": "worker-1",
        "owner": "forge",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "forgeqa", "uid": 1001, "gid": 1001, "home": root.join("home")},
        "workspace_root": root.join("ws"),
        "state_root": root.join("state"),
        "projects": {"homelab": root.join("repo")},
        "profiles": {"codex-author": {"backend": "codex", "model": "gpt-5", "modes": ["plan", "review", "implement"]}},
        "binaries": {"codex": "/usr/local/bin/codex"},
        "allow_implement": true
    })).unwrap();

    let run_calls = Arc::new(AtomicUsize::new(0));
    let handles = StoreHandles {
        worker: Box::new(StubStore {
            append_fail_once: Mutex::new(true),
        }),
        renew: Box::new(StubStore::default()),
        progress: Box::new(StubStore::default()),
        contexts: Box::new(StubCtx),
        reconciler: Box::new(StubRec),
    };
    let mut worker = CodingWorker::new(
        config.clone(),
        handles,
        Box::new(StubRunner {
            calls: Arc::clone(&run_calls),
        }),
        Box::new(StubWs),
        Box::new(StubSup),
        Box::new(crate::boot::memory::FakeGit::returning("")),
        None,
        Box::new(NullCooldown::new(&config)),
        None,
        None,
        None,
        None,
        Some(Arc::new(StubValidator {
            target_ok: true,
            pass_after: 1,
        })),
        Arc::new(|| 1_700_000_000.0),
        StopFlag::new(),
    );

    let l = lease();
    let ws = WorkspaceLease {
        path: root.join("ws"),
        repository: root.join("repo"),
        git_directory: root.join("repo/.git"),
        task_id: l.task_id.clone(),
        base_revision: l.base_revision.clone(),
        source_repository: None,
        execution_branch: None,
    };
    let ctl = Arc::new(crate::worker::AttemptControl::new());
    let ctx = InvocationContexts {
        peer: Some(crate::contexts::PeerReviewContext {
            content: b"{}".to_vec(),
            sha256: "a".repeat(64),
            workflow_id: "55555555-5555-4555-8555-555555555555".into(),
            workflow_review_id: "66666666-6666-4666-8666-666666666666".into(),
            target_kind: "plan".into(),
        }),
        ..Default::default()
    };
    let mut outcome = worker.run_review(&l, &ws, &ctl, ctx).unwrap();
    assert_eq!(outcome.text, "verdict-1");
    assert_eq!(run_calls.load(Ordering::SeqCst), 2);

    // publish_attempt retries append_result & succeeds; re-spooling matches or rejects mismatch.
    let receipt = worker
        .publish_attempt(&l, &mut outcome, None)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.status, "awaiting_review");
    let matching_manifest = ResultManifest {
        sha256: crate::contexts::sha256_hex(outcome.text.as_bytes()),
        byte_count: outcome.text.len() as i64,
        chunk_count: 1,
    };
    assert!(worker
        .spool_result(&l, outcome.text.as_bytes(), &matching_manifest)
        .is_ok());
    let wrong_manifest = ResultManifest {
        sha256: crate::contexts::sha256_hex(b"abc"),
        byte_count: 3,
        chunk_count: 1,
    };
    assert!(worker.spool_result(&l, b"abc", &wrong_manifest).is_err());

    let mut bad_lease = l.clone();
    bad_lease.attempt_id = "not-a-uuid".into();
    assert!(worker
        .spool_result(&bad_lease, b"abc", &wrong_manifest)
        .is_err());

    // >1024 chunks converts outcome to failed without chunking error.
    let mut huge = outcome;
    huge.text = "x".repeat(crate::runner::CHUNK_BYTES * 1025);
    let r2 = worker
        .publish_attempt(&l, &mut huge, None)
        .unwrap()
        .unwrap();
    assert_eq!(r2.status, "failed");

    let _ = std::fs::remove_dir_all(&root);
}
