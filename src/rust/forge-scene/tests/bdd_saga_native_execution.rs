//! Bindings for features/saga_native_execution.feature:
//! drives real `WorkApiService` admission + real `CodingWorker::run_once`
//! (built through `CodingWorkerFactory`) over the single shared `SagaDb`.

#[path = "saga_worker_harness.rs"]
mod saga_worker_harness;

use std::sync::Arc;

use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::boot::memory::{
    register as register_work_memory, FakeCatalog, MemorySeed, StubPorts,
};
use forge_work::boot::{register as register_work_boot, Config as WorkBootConfig};
use forge_work::port_admission::WorkAdmissionPort;
use forge_work::work_api::{
    decode, NoPolicyIdentity, WorkApiService, WorkCatalogPort, WorkDestination,
};
use forge_work::work_config::{native_policy_matches, parse_work_config, WorkApiConfig};
use forge_work::work_error::WorkError;
use forge_work::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use forge_work::work_types::{ControlOutcome, PolicyIdentity};
use forge_work::WorkCatalog;
use saga_worker_harness::saga_harness::{lock_db, shared_db, submit_task, SharedDb};
use saga_worker_harness::{
    build_coding_worker_with_delivery, saga_worker_config, BuiltWorker, ManualClock, ProfileSpec,
    RunnerScript, SafeTempDir,
};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_native_execution.feature");
const PROJECT: &str = "homelab";
const BASE_REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct SagaCatalogPort;

impl WorkCatalogPort for SagaCatalogPort {
    fn catalog(&self, _config: &WorkApiConfig) -> Result<Value, WorkError> {
        Ok(json!({"projects": [PROJECT], "profiles": ["codex-author", "codex-reviewer"]}))
    }
}

struct SagaAdmissionPort {
    db: SharedDb,
}

impl WorkAdmissionPort for SagaAdmissionPort {
    fn submit(&self, request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
        let mut db = lock_db(&self.db);
        submit_task(&mut db, request)
    }

    fn cancel(&self, _request: &CancelRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("cancel not exercised in saga_native_execution")
    }

    fn resume(&self, _request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("resume not exercised in saga_native_execution")
    }

    fn accept(&self, _request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("accept not exercised in saga_native_execution")
    }

    fn policy_identity(
        &self,
        _project_alias: &str,
        kind: &str,
        snapshot: &Value,
    ) -> Result<PolicyIdentity, WorkError> {
        Ok(PolicyIdentity {
            kind: kind.to_string(),
            digest: snapshot["policy_digest"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        })
    }

    fn policy_drifted(&self, workflow_id: Uuid, snapshot: &Value) -> Result<bool, WorkError> {
        let db = lock_db(&self.db);
        let Some(wf) = db.workflows.get(&workflow_id.to_string()) else {
            return Ok(false);
        };
        Ok(wf["policy_digest"] != snapshot["policy_digest"])
    }
}

fn work_config() -> WorkApiConfig {
    parse_work_config(&json!({
        "owner": "forge-owner",
        "allowed_projects": [PROJECT],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex",
            },
            "codex-reviewer": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
            },
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "codex-author",
                "reviewer_profile": "codex-reviewer",
            },
        },
    }))
    .expect("valid work config")
}

struct World {
    root: Option<SafeTempDir>,
    db: SharedDb,
    catalog: Option<Singleton<WorkCatalog>>,
    config: Option<WorkApiConfig>,
    script: RunnerScript,
    worker: Option<BuiltWorker>,
    task_id: Option<Uuid>,
    correlation_id: Option<String>,
    worker_claimed: Option<bool>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            root: None,
            db: shared_db(),
            catalog: None,
            config: None,
            script: RunnerScript::new(),
            worker: None,
            task_id: None,
            correlation_id: None,
            worker_claimed: None,
        }
    }
}

impl World {
    fn assemble(
        &mut self,
        delivery: Option<forge_work::worker::worker::WorkDeliveryFactory>,
    ) -> Result<(), String> {
        let root = SafeTempDir::new("saga-native-exec")?;
        let frozen = Registry::new()
            .register(register_work_memory(MemorySeed::default()).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?
            .register(
                register_work_boot(WorkBootConfig::new(vec![FakeCatalog::sample_project(
                    PROJECT,
                )]))
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?;
        let (((), _mem), work_f) = frozen.into_factories();
        self.catalog = Some(Singleton::new(
            work_f.catalog.create().map_err(|e| e.to_string())?,
        ));
        self.config = Some(work_config());
        lock_db(&self.db).main_head = Some(BASE_REV.to_string());

        let wcfg = saga_worker_config(
            &root,
            "worker-native-1",
            "forge-owner",
            PROJECT,
            &[ProfileSpec::codex_author()],
        )?;
        let built = build_coding_worker_with_delivery(
            self.db.clone(),
            &root,
            wcfg,
            PROJECT,
            BASE_REV,
            self.script.clone(),
            ManualClock::new(1_700_000_000.0),
            delivery,
        )?;
        self.worker = Some(built);
        self.root = Some(root);
        Ok(())
    }

    fn submit_plan(&mut self) -> Result<(), String> {
        let svc = self.service();
        let cfg = self.config.as_ref().expect("config");
        let digest = live_policy_digest(cfg);
        let req_id = "native-exec-req-1";
        let body = json!({
            "kind": "work_submit",
            "request_id": req_id,
            "project_alias": PROJECT,
            "base_revision": BASE_REV,
            "mode": "plan",
            "agent_profile": "codex-author",
            "prompt": "Plan the native execution saga",
            "acceptance_criteria": "All saga gates pass",
            "idempotency_key": "native-exec-submit-1",
            "workflow_policy_digest": digest,
        });
        let decoded = decode(WorkDestination::Submit, req_id, &body)
            .map_err(|e| format!("decode failed: {e:?}"))?;
        let (status, resp) = svc
            .dispatch(WorkDestination::Submit, req_id, decoded, None)
            .map_err(|e| format!("dispatch failed: {e:?}"))?;
        ensure(
            status == 202,
            format!("expected 202 Accepted, got {status}"),
        )?;
        let task_id_str = resp["event"]["task_id"]
            .as_str()
            .ok_or("missing task_id in submit response")?;
        let corr = {
            let db = lock_db(&self.db);
            db.tasks[task_id_str]["correlation_id"]
                .as_str()
                .ok_or("missing correlation_id on admitted task")?
                .to_string()
        };
        self.task_id =
            Some(Uuid::parse_str(task_id_str).map_err(|e| format!("parse task_id: {e}"))?);
        self.correlation_id = Some(corr);
        Ok(())
    }
    fn service(&self) -> WorkApiService {
        let config = self.config.clone().expect("work config assembled");
        let catalog = self
            .catalog
            .as_ref()
            .expect("catalog assembled")
            .acquire()
            .expect("singleton catalog")
            .clone();
        let stub = Arc::new(StubPorts);
        let admission = Arc::new(SagaAdmissionPort {
            db: self.db.clone(),
        });
        WorkApiService::new(
            config,
            stub.clone(),
            admission,
            stub,
            Arc::new(SagaCatalogPort),
            catalog,
            None,
            None,
            Arc::new(NoPolicyIdentity),
        )
        .expect("WorkApiService builds cleanly")
    }
}

fn live_policy_digest(config: &WorkApiConfig) -> String {
    let policy = config
        .project_workflow(PROJECT)
        .expect("project workflow configured");
    let snapshot = policy
        .snapshot(config, &config.repair_policy, &native_policy_matches)
        .expect("workflow snapshot resolves");
    snapshot["policy_digest"]
        .as_str()
        .expect("policy_digest present")
        .to_string()
}

#[test]
fn saga_native_execution_feature() {
    let steps = Steps::<World>::new()
        .given(
            "a native coding worker can claim tasks admitted to the shared store",
            |w, _| w.assemble(None),
        )
        .given(
            "the scripted coding runner can return a completed plan reply",
            |w, _| {
                w.script.push_succeed(
                    "# Implementation Plan\nStep 1: wire native execution saga.\n",
                    "Plan completed cleanly.",
                );
                Ok(())
            },
        )
        .when(
            "a plan task is submitted through the work service",
            |w, _| w.submit_plan(),
        )
        .when("the native coding worker runs one poll cycle", |w, _| {
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("run_once failed: {e}"))?;
            w.worker_claimed = Some(claimed);
            Ok(())
        })
        .then(
            "the task reaches awaiting review with a verified result manifest",
            |w, _| {
                ensure(
                    w.worker_claimed == Some(true),
                    "worker must claim and process the submitted task",
                )?;
                let task_id = w.task_id.ok_or("task_id missing")?;
                let db = lock_db(&w.db);
                let task = db
                    .tasks
                    .get(&task_id.to_string())
                    .ok_or("task row missing")?;
                ensure(
                    task["status"] == json!("awaiting_review"),
                    format!("expected awaiting_review, got {}", task["status"]),
                )?;
                ensure(
                    task["revision"] == json!(3),
                    format!("expected revision 3 (1->2->3), got {}", task["revision"]),
                )?;
                let manifest = &task["result_manifest"];
                ensure(
                    manifest["sha256"].as_str().map(str::len) == Some(64),
                    format!("expected 64-char manifest sha256, got {manifest}"),
                )?;
                ensure(
                    manifest["chunk_count"].as_i64() == Some(1),
                    format!("expected 1 chunk, got {manifest}"),
                )?;
                let attempt_id = task["attempt_id"].as_str().ok_or("missing attempt_id")?;
                let attempt = db.attempts.get(attempt_id).ok_or("missing attempt row")?;
                ensure(
                    attempt["stop_proof"]["scope_stopped"] == json!(true),
                    "attempt stop proof must verify scope stopped",
                )?;
                ensure(
                    attempt["result_text"]
                        .as_str()
                        .is_some_and(|s| s.contains("Implementation Plan")),
                    "attempt result_text must contain the spooled reply",
                )
            },
        )
        .then(
            "the ordered event stream records queued started checkpoint and awaiting review under one correlation id",
            |w, _| {
                let task_id = w.task_id.ok_or("task_id missing")?;
                let expected_corr = w.correlation_id.as_deref().ok_or("correlation_id missing")?;
                let db = lock_db(&w.db);
                let kinds = db.event_kinds(task_id);
                ensure(
                    kinds == vec!["queued", "started", "checkpoint", "awaiting_review"],
                    format!("unexpected event sequence: {kinds:?}"),
                )?;
                let events = db.task_events(task_id);
                for ev in &events {
                    ensure(
                        ev["correlation_id"].as_str() == Some(expected_corr),
                        format!(
                            "event {} had correlation_id {:?}, expected {expected_corr}",
                            ev["kind"], ev["correlation_id"]
                        ),
                    )?;
                }
                Ok(())
            },
        )
        .then(
            "the workspace lease is released cleanly with a reconciliation receipt at the current revision",
            |w, _| {
                let built = w.worker.as_ref().ok_or("worker missing")?;
                ensure(
                    built.workspaces.active_leases() == 0,
                    format!(
                        "workspace lease leaked: {} active",
                        built.workspaces.active_leases()
                    ),
                )?;
                ensure(
                    built.workspaces.acquire_count() == 1
                        && built.workspaces.release_count() == 1,
                    format!(
                        "expected 1 acquire / 1 release, got {}/{}",
                        built.workspaces.acquire_count(),
                        built.workspaces.release_count()
                    ),
                )?;
                let task_id = w.task_id.ok_or("task_id missing")?;
                let db = lock_db(&w.db);
                let task = &db.tasks[&task_id.to_string()];
                let receipt_id = task["reconciliation_receipt_id"]
                    .as_str()
                    .ok_or("missing reconciliation_receipt_id on task")?;
                let receipt = db
                    .receipts
                    .get(receipt_id)
                    .ok_or("reconciliation receipt missing")?;
                ensure(
                    receipt["task_revision"] == task["revision"],
                    format!(
                        "receipt revision {} != task revision {}",
                        receipt["task_revision"], task["revision"]
                    ),
                )?;
                ensure(
                    receipt["workspace_digest"].as_str().map(str::len) == Some(64),
                    "receipt must persist a 64-char workspace digest",
                )
            },
        );

    verify(FEATURE, &steps).expect("saga_native_execution.feature passed");
}

/// The exhausted notification has already disappeared from the broker. The
/// normal registered worker must claim the durable task, execute it once, then
/// leave the completed attempt and its original event lineage alone.
#[test]
fn a_missing_task_hint_still_drives_the_durable_plan_once() {
    use forge_work::worker::{error::WorkerError, lease::Lease, ports_store::WorkDeliveryPort};
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct EmptyBroker(Arc<AtomicUsize>);
    impl WorkDeliveryPort for EmptyBroker {
        fn claim(
            &mut self,
            worker: &str,
            incarnation: &str,
            profiles: &[String],
        ) -> Result<Option<Lease>, WorkerError> {
            assert_eq!(worker, "worker-native-1");
            assert!(Uuid::parse_str(incarnation).is_ok());
            assert_eq!(profiles, ["codex-author"]);
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(None)
        }
    }
    let mut world = World::default();
    let pulls = Arc::new(AtomicUsize::new(0));
    let count = pulls.clone();
    world
        .assemble(Some(Box::new(move |_| {
            Ok(Box::new(EmptyBroker(count.clone())))
        })))
        .unwrap();
    world.submit_plan().unwrap();
    world
        .script
        .push_succeed("Plan from durable work", "Plan complete.");
    let worker = &mut world.worker.as_mut().unwrap().worker;
    assert!(worker.run_once().unwrap());
    assert!(!worker.run_once().unwrap());
    assert_eq!(world.script.invocations().len(), 1);
    assert_eq!(pulls.load(Ordering::SeqCst), 2);
    let db = lock_db(&world.db);
    assert_eq!(
        db.event_kinds(world.task_id.unwrap()),
        ["queued", "started", "checkpoint", "awaiting_review"]
    );
}

#[path = "native_execution/broker_claim.rs"]
mod broker_claim;
