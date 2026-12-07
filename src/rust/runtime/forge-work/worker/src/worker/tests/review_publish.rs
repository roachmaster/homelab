use super::super::*;
use super::fixture::lease;
use crate::worker::runner::{InvocationContexts, RunCallbacks};
use crate::worker::types::{CliOutcome, PublishReceipt, ResultManifest};
use crate::worker::workspace::WorkspaceLease;
use serde_json::Value;

#[test]
fn engine_run_review_publish_attempt_and_spool_result_cover_branches() {
    use crate::worker::boot::memory::NullCooldown;
    use crate::worker::ports_worker::{PeerReviewValidatorPort, VerdictCheckFailure};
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
            _: &[crate::worker::types::AdvertisedProfile],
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
        ) -> Result<Option<crate::worker::types::RenewDeadline>, WorkerError> {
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
        ) -> Result<Option<crate::worker::types::NativeDeliveryContext>, WorkerError> {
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
            _: &crate::worker::types::Invocation,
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
    let config = crate::worker::config::parse_config(&serde_json::json!({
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
        Box::new(crate::worker::boot::memory::FakeGit::returning("")),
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
    let ctl = Arc::new(crate::worker::worker::AttemptControl::new());
    let ctx = InvocationContexts {
        peer: Some(crate::worker::contexts::PeerReviewContext {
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
        sha256: crate::worker::contexts::sha256_hex(outcome.text.as_bytes()),
        byte_count: outcome.text.len() as i64,
        chunk_count: 1,
    };
    assert!(worker
        .spool_result(&l, outcome.text.as_bytes(), &matching_manifest)
        .is_ok());
    let wrong_manifest = ResultManifest {
        sha256: crate::worker::contexts::sha256_hex(b"abc"),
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
    huge.text = "x".repeat(crate::worker::runner::CHUNK_BYTES * 1025);
    let r2 = worker
        .publish_attempt(&l, &mut huge, None)
        .unwrap()
        .unwrap();
    assert_eq!(r2.status, "failed");

    let _ = std::fs::remove_dir_all(&root);
}
