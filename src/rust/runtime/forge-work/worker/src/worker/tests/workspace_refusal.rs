use super::super::*;
use super::fixture::lease;
use crate::worker::runner::{InvocationContexts, RunCallbacks};
use crate::worker::types::{CliOutcome, PublishReceipt, ResultManifest};
use crate::worker::workspace::WorkspaceLease;
use serde_json::Value;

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
            _profiles: &[crate::worker::types::AdvertisedProfile],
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
        ) -> Result<Option<crate::worker::types::RenewDeadline>, WorkerError> {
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
        ) -> Result<Option<crate::worker::types::NativeDeliveryContext>, WorkerError> {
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
            _invocation: &crate::worker::types::Invocation,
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

    let config = crate::worker::config::parse_config(&serde_json::json!({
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
    let cooldowns = crate::worker::boot::memory::NullCooldown::new(&config);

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
        Box::new(crate::worker::boot::memory::FakeGit::returning("")),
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
