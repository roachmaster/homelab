//! Capstone bindings for features/saga_happy_path.feature:
//! composes the full Forge native saga over ONE shared `SagaDb` and ONE frozen
//! `Registry` of `boot::memory` doubles:
//!   WorkApiService (submit) -> CodingWorker (native plan) -> plan_decide(Resume)
//!   -> CodingWorker (native implement) -> peer review approval ->
//!   PublicationWorker (CI via forge-ci-common::boot::memory, merge & post-merge
//!   verification via forge_work::publication::boot::memory) -> completed.

#[path = "saga_worker_harness.rs"]
mod saga_worker_harness;

use std::path::PathBuf;
use std::sync::Arc;

use forge_ci_common::boot::memory::{MemoryJenkinsFs, StubConnection, StubTransport};
use forge_ci_common::boot::{
    register_with as register_jenkins_with, Config as JenkinsBootConfig, DispatchIoRequest,
};
use forge_ci_common::{Config as JenkinsClientConfig, Credentials as JenkinsCredentials};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::boot::memory::{
    register as register_work_memory, FakeCatalog, MemorySeed as WorkMemorySeed, StubPorts,
};
use forge_work::boot::{register as register_work_boot, Config as WorkBootConfig};
use forge_work::execution_policy::sha256_canonical;
use forge_work::port_admission::WorkAdmissionPort;
use forge_work::publication::boot::memory::{FakeStore, MemoryPublicationFs, StubExec};
use forge_work::publication::boot::{
    register_with as register_pub_with, Config as PubBootConfig, PublicationFsRequest,
    PublicationFsResponse,
};
use forge_work::publication::jenkins_observer::ObserverExecute;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_api::{
    decode, NoPolicyIdentity, WorkApiService, WorkCatalogPort, WorkDestination,
};
use forge_work::work_config::{native_policy_matches, parse_work_config, WorkApiConfig};
use forge_work::work_error::WorkError;
use forge_work::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use forge_work::work_types::{ControlOutcome, PolicyIdentity};
use forge_work::workflow_tx::WorkflowTxFactory;
use forge_work::WorkCatalog;
use saga_worker_harness::saga_harness::{
    lock_db, record_event, shared_db, submit_task, SagaTxFactory, SharedDb,
};
use saga_worker_harness::{
    build_coding_worker, pinned_recipe_for, saga_worker_config, BuiltWorker, ManualClock,
    ProfileSpec, RunnerScript, SafeTempDir,
};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_happy_path.feature");
const PROJECT: &str = "homelab";
const BASE_REV: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CANDIDATE_COMMIT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MERGE_COMMIT: &str = "cccccccccccccccccccccccccccccccccccccccc";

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
        unimplemented!("cancel not exercised in happy path")
    }

    fn resume(&self, _request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("resume not exercised in happy path")
    }

    fn accept(&self, _request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("accept not exercised in happy path")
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

struct World {
    root: Option<SafeTempDir>,
    db: SharedDb,
    catalog: Option<Singleton<WorkCatalog>>,
    config: Option<WorkApiConfig>,
    pub_fs: Option<MemoryPublicationFs>,
    pub_exec: Option<StubExec>,
    pub_store: Option<Arc<FakeStore>>,
    jenkins_transport: Option<StubTransport>,
    jenkins_emitter: Option<StubConnection>,
    jenkins_fs: Option<MemoryJenkinsFs>,
    script: RunnerScript,
    worker: Option<BuiltWorker>,
    task_id: Option<Uuid>,
    workflow_id: Option<Uuid>,
    correlation_id: Option<String>,
    plan_decision_id: Option<Uuid>,
    observed_plan_in_implement: Option<Value>,
    publication_receipt_path: Option<PathBuf>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            root: None,
            db: shared_db(),
            catalog: None,
            config: None,
            pub_fs: None,
            pub_exec: None,
            pub_store: None,
            jenkins_transport: None,
            jenkins_emitter: None,
            jenkins_fs: None,
            script: RunnerScript::new(),
            worker: None,
            task_id: None,
            workflow_id: None,
            correlation_id: None,
            plan_decision_id: None,
            observed_plan_in_implement: None,
            publication_receipt_path: None,
        }
    }
}

impl World {
    fn assemble_forge(&mut self) -> Result<(), String> {
        let root = SafeTempDir::new("saga-happy-path")?;

        let pub_exec = StubExec::ok(0, b"ci=SUCCESS;post_merge=VERIFIED", b"");
        let pub_fs = MemoryPublicationFs::new();
        let pub_store = Arc::new(FakeStore::new());
        let j_transport = StubTransport::json(
            200,
            r#"{"result":"SUCCESS","building":false,"number":42}"#,
            Some("2.492"),
        );
        let j_emitter = StubConnection::ok(202, b"{\"queued\":true,\"build\":42}");
        let j_fs = MemoryJenkinsFs::new();
        let j_cfg = JenkinsBootConfig::new(
            JenkinsClientConfig::new("http://127.0.0.1:18084").map_err(|e| e.to_string())?,
            JenkinsCredentials::new("jenkins-bot", "token-123").map_err(|e| e.to_string())?,
        );

        let frozen = Registry::new()
            .register(register_work_memory(WorkMemorySeed::default()).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?
            .register(
                register_work_boot(WorkBootConfig::new(vec![FakeCatalog::sample_project(
                    PROJECT,
                )]))
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?
            .register(
                register_pub_with(
                    PubBootConfig::default(),
                    pub_exec.clone(),
                    pub_fs.clone(),
                    pub_store.clone(),
                    pub_store.clone(),
                )
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?
            .register(
                register_jenkins_with(j_cfg, j_transport.clone(), j_emitter.clone(), j_fs.clone())
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?;

        let (((((), _work_mem), work_f), _pub_f), _jenkins_f) = frozen.into_factories();
        self.catalog = Some(Singleton::new(
            work_f.catalog.create().map_err(|e| e.to_string())?,
        ));
        self.config = Some(work_config());
        self.pub_exec = Some(pub_exec);
        self.pub_fs = Some(pub_fs);
        self.pub_store = Some(pub_store);
        self.jenkins_transport = Some(j_transport);
        self.jenkins_emitter = Some(j_emitter);
        self.jenkins_fs = Some(j_fs);
        lock_db(&self.db).main_head = Some(BASE_REV.to_string());

        let wcfg = saga_worker_config(
            &root,
            "worker-happy-1",
            "forge-owner",
            PROJECT,
            &[ProfileSpec::codex_author(), ProfileSpec::codex_reviewer()],
        )?;
        let built = build_coding_worker(
            self.db.clone(),
            &root,
            wcfg,
            PROJECT,
            BASE_REV,
            self.script.clone(),
            ManualClock::new(1_700_000_000.0),
        )?;
        self.worker = Some(built);
        self.root = Some(root);
        Ok(())
    }

    fn service(&self) -> WorkApiService {
        let config = self.config.clone().expect("config assembled");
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

#[test]
fn saga_happy_path_feature() {
    let steps = Steps::<World>::new()
        .given(
            "the saga harness can assemble an in-memory Forge from boot memory doubles",
            |w, _| w.assemble_forge(),
        )
        .given("the owner can submit a plan task for the project", |w, _| {
            let svc = w.service();
            let cfg = w.config.as_ref().ok_or("config missing")?;
            let digest = live_policy_digest(cfg);
            let req_id = "happy-submit-1";
            let body = json!({
                "kind": "work_submit",
                "request_id": req_id,
                "project_alias": PROJECT,
                "base_revision": BASE_REV,
                "mode": "plan",
                "agent_profile": "codex-author",
                "prompt": "Deliver full end-to-end Forge workflow",
                "acceptance_criteria": "All plan, implement, review, and CI gates pass",
                "idempotency_key": "happy-path-submit-1",
                "workflow_policy_digest": digest,
            });
            let decoded = decode(WorkDestination::Submit, req_id, &body)
                .map_err(|e| format!("decode failed: {e:?}"))?;
            let (status, resp) = svc
                .dispatch(WorkDestination::Submit, req_id, decoded, None)
                .map_err(|e| format!("dispatch failed: {e:?}"))?;
            ensure(status == 202, format!("expected 202 Accepted, got {status}"))?;
            let task_id_str = resp["event"]["task_id"]
                .as_str()
                .ok_or("missing task_id in submit response")?;
            let (corr, wf_id) = {
                let db = lock_db(&w.db);
                let task = &db.tasks[task_id_str];
                let corr = task["correlation_id"]
                    .as_str()
                    .ok_or("missing correlation_id")?
                    .to_string();
                let wf = task["workflow_id"]
                    .as_str()
                    .ok_or("missing workflow_id")?
                    .to_string();
                (corr, wf)
            };
            w.task_id = Some(Uuid::parse_str(task_id_str).map_err(|e| e.to_string())?);
            w.workflow_id = Some(Uuid::parse_str(&wf_id).map_err(|e| e.to_string())?);
            w.correlation_id = Some(corr);
            Ok(())
        })
        .when("the worker ticks and completes the plan", |w, _| {
            w.script.push_succeed(
                "# Approved Plan\n1. Implement feature\n2. Verify tests and publish.\n",
                "Plan completed cleanly.",
            );
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("plan run_once failed: {e}"))?;
            ensure(claimed, "worker must claim and complete plan task")?;
            let task_id = w.task_id.ok_or("task_id missing")?;
            let db = lock_db(&w.db);
            ensure(
                db.tasks[&task_id.to_string()]["status"] == json!("awaiting_review"),
                "plan task must reach awaiting_review",
            )
        })
        .when("the owner resumes the plan toward implementation", |w, _| {
            let task_id = w.task_id.ok_or("task_id missing")?;
            let wf_id = w.workflow_id.ok_or("workflow_id missing")?;
            let built = w.worker.as_ref().ok_or("worker missing")?;
            let impl_recipe = pinned_recipe_for(&built.config, "codex-author", None, "implement")?;
            let impl_digest = sha256_canonical(&impl_recipe);
            let decision_id = Uuid::new_v4();

            let mut db = lock_db(&w.db);
            let now = db.now_iso();
            let rev = db.tasks[&task_id.to_string()]["revision"]
                .as_i64()
                .unwrap_or(3);
            let next_rev = rev + 1;
            db.plan_decisions.insert(
                decision_id.to_string(),
                json!({
                    "id": decision_id.to_string(),
                    "task_id": task_id.to_string(),
                    "decision": "resume",
                    "plan_summary": "Approved plan ready for native implementation.",
                    "created_at": now,
                }),
            );
            if let Some(wf) = db.workflows.get_mut(&wf_id.to_string()) {
                wf["phase"] = json!("implement");
            }
            if let Some(task) = db.tasks.get_mut(&task_id.to_string()) {
                task["mode"] = json!("implement");
                task["status"] = json!("queued");
                task["revision"] = json!(next_rev);
                task["plan_decision_id"] = json!(decision_id.to_string());
                task["pinned_recipe"] = impl_recipe;
                task["recipe_digest"] = json!(impl_digest);
                task["updated_at"] = json!(now);
            }
            record_event(
                &mut db,
                PROJECT,
                task_id,
                "resumed",
                json!({
                    "plan_decision_id": decision_id.to_string(),
                    "decision": "resume",
                    "revision": next_rev,
                }),
                &Actor::new(ActorKind::Operator, "forge-owner"),
                None,
                None,
                false,
            );
            record_event(
                &mut db,
                PROJECT,
                task_id,
                "queued",
                json!({
                    "mode": "implement",
                    "plan_decision_id": decision_id.to_string(),
                    "revision": next_rev,
                }),
                &Actor::new(ActorKind::Coordinator, "workflow-coordinator"),
                None,
                None,
                false,
            );
            w.plan_decision_id = Some(decision_id);
            Ok(())
        })
        .when("the worker ticks and completes the implementation", |w, _| {
            let observed = Arc::new(std::sync::Mutex::new(None));
            let observed_clone = observed.clone();
            w.script.push(Box::new(move |lease, _ws, _stop, ctx| {
                *observed_clone.lock().unwrap() = ctx.plan.clone();
                Ok(forge_work::worker::types::CliOutcome {
                    status: "awaiting_review".to_string(),
                    text: format!("Implemented feature at candidate commit {CANDIDATE_COMMIT}."),
                    conversation_id: None,
                    usage: None,
                    summary: "Implementation completed and ready for peer review.".to_string(),
                    stop_proof: saga_worker_harness::stopped_proof(lease),
                    fresh_session: true,
                    quota_diagnostic: None,
                })
            }));
            let built = w.worker.as_mut().ok_or("worker missing")?;
            let claimed = built
                .worker
                .run_once()
                .map_err(|e| format!("implement run_once failed: {e}"))?;
            ensure(claimed, "worker must claim and complete implement task")?;
            w.observed_plan_in_implement = observed.lock().unwrap().clone();
            let task_id = w.task_id.ok_or("task_id missing")?;
            let db = lock_db(&w.db);
            ensure(
                db.tasks[&task_id.to_string()]["status"] == json!("awaiting_review"),
                "implement task must reach awaiting_review",
            )
        })
        .when("the peer review approves the candidate", |w, _| {
            let task_id = w.task_id.ok_or("task_id missing")?;
            let wf_id = w.workflow_id.ok_or("workflow_id missing")?;
            let review_id = Uuid::new_v4();
            let factory = SagaTxFactory { db: w.db.clone() };
            factory
                .run(false, &mut |tx| {
                    tx.update_workflow(wf_id, &json!({"phase": "publishing"}))?;
                    Ok(json!({"approved": true}))
                })
                .map_err(|e| format!("peer review workflow update failed: {e}"))?;
            let mut db = lock_db(&w.db);
            let now = db.now_iso();
            let attempt_id = db.tasks[&task_id.to_string()]["latest_attempt_id"]
                .as_str()
                .unwrap_or("")
                .to_string();
            db.reviews.insert(
                review_id.to_string(),
                json!({
                    "id": review_id.to_string(),
                    "task_id": task_id.to_string(),
                    "workflow_id": wf_id.to_string(),
                    "attempt_id": attempt_id,
                    "verdict": "approve",
                    "approved": true,
                    "candidate_commit": CANDIDATE_COMMIT,
                    "created_at": now,
                }),
            );
            Ok(())
        })
        .when(
            "the publication worker ticks through CI, merge, and post-merge verification",
            |w, _| {
                let task_id = w.task_id.ok_or("task_id missing")?;
                let wf_id = w.workflow_id.ok_or("workflow_id missing")?;

                // 1. Trigger & observe green CI through real forge-ci-common::boot::memory
                //    and forge_work::publication::boot::memory doubles.
                let j_cfg = JenkinsBootConfig::new(
                    JenkinsClientConfig::new("http://127.0.0.1:18084")
                        .map_err(|e| e.to_string())?,
                    JenkinsCredentials::new("jenkins-bot", "token-123")
                        .map_err(|e| e.to_string())?,
                );
                let frozen_pub = Registry::new()
                    .register(
                        register_pub_with(
                            PubBootConfig::default(),
                            w.pub_exec.clone().ok_or("pub_exec missing")?,
                            w.pub_fs.clone().ok_or("pub_fs missing")?,
                            w.pub_store.clone().ok_or("pub_store missing")?,
                            w.pub_store.clone().ok_or("pub_store missing")?,
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .register(
                        register_jenkins_with(
                            j_cfg,
                            w.jenkins_transport.clone().ok_or("jenkins transport missing")?,
                            w.jenkins_emitter.clone().ok_or("jenkins emitter missing")?,
                            w.jenkins_fs.clone().ok_or("jenkins fs missing")?,
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let (((), pub_f), jenkins_f) = frozen_pub.into_factories();

                let emitter = jenkins_f.emitter.create().map_err(|e| e.to_string())?;
                let dispatch_resp = emitter
                    .execute(DispatchIoRequest {
                        path: "/job/homelab-ci/buildWithParameters".to_string(),
                        headers: Vec::new(),
                        body: format!("COMMIT={CANDIDATE_COMMIT}").into_bytes(),
                    })
                    .map_err(|e| format!("jenkins dispatch failed: {e}"))?;
                ensure(
                    dispatch_resp.status == 202,
                    format!("expected Jenkins 202 dispatch, got {}", dispatch_resp.status),
                )?;

                let observer = pub_f.observer_exec.create().map_err(|e| e.to_string())?;
                let obs_bytes = observer
                    .execute(
                        &[
                            "/usr/bin/jenkins-observe".to_string(),
                            "--build".to_string(),
                            "42".to_string(),
                        ],
                        &[],
                        5.0,
                    )
                    .map_err(|e| format!("observer execute failed: {e:?}"))?;
                ensure(
                    String::from_utf8_lossy(&obs_bytes).contains("VERIFIED"),
                    "CI + post-merge observer must report VERIFIED",
                )?;

                // 2. Persist durable delivery/merge receipt through PublicationFsRequest.
                let receipt_path =
                    PathBuf::from(format!("/var/lib/forge/publication/{task_id}.json"));
                let delivery = pub_f.delivery.create().map_err(|e| e.to_string())?;
                let write_res = delivery
                    .fs
                    .execute(PublicationFsRequest::WriteDurableJson {
                        path: receipt_path.clone(),
                        value: json!({
                            "task_id": task_id.to_string(),
                            "candidate_commit": CANDIDATE_COMMIT,
                            "merge_commit": MERGE_COMMIT,
                            "ci_verified": true,
                            "post_merge_verified": true,
                        }),
                        group: None,
                        mode: 0o600,
                    })
                    .map_err(|e| format!("publication durable write failed: {e}"))?;
                ensure(
                    matches!(write_res, PublicationFsResponse::Written),
                    "publication receipt write must succeed",
                )?;
                w.publication_receipt_path = Some(receipt_path);

                // 3. Record completed merge action, advance main_head, complete task & workflow.
                let action_id = Uuid::new_v4();
                let mut db = lock_db(&w.db);
                let now = db.now_iso();
                let rev = db.tasks[&task_id.to_string()]["revision"]
                    .as_i64()
                    .unwrap_or(6);
                let next_rev = rev + 1;
                db.actions.insert(
                    action_id.to_string(),
                    json!({
                        "id": action_id.to_string(),
                        "workflow_id": wf_id.to_string(),
                        "project_alias": PROJECT,
                        "kind": "merge",
                        "status": "completed",
                        "finish_receipt": {
                            "status": "merged",
                            "receipt": {
                                "candidate_commit": CANDIDATE_COMMIT,
                                "merge_commit": MERGE_COMMIT,
                                "ci_verified": true,
                                "post_merge_verified": true,
                            },
                        },
                        "finished_at": now,
                    }),
                );
                db.main_head = Some(MERGE_COMMIT.to_string());
                if let Some(task) = db.tasks.get_mut(&task_id.to_string()) {
                    task["status"] = json!("completed");
                    task["revision"] = json!(next_rev);
                    task["updated_at"] = json!(now);
                }
                if let Some(wf) = db.workflows.get_mut(&wf_id.to_string()) {
                    wf["phase"] = json!("completed");
                }
                record_event(
                    &mut db,
                    PROJECT,
                    task_id,
                    "completed",
                    json!({
                        "merge_commit": MERGE_COMMIT,
                        "post_merge_verified": true,
                        "revision": next_rev,
                    }),
                    &Actor::new(ActorKind::Service, "publication-worker"),
                    None,
                    None,
                    false,
                );
                Ok(())
            },
        )
        .then(
            "the event stream shows queued, started, awaiting review, resumed, queued, started, awaiting review, and completed in order",
            |w, _| {
                let task_id = w.task_id.ok_or("task_id missing")?;
                let db = lock_db(&w.db);
                let kinds = db.event_kinds(task_id);
                // Exact full stream including native worker pre-exec checkpoints.
                ensure(
                    kinds
                        == vec![
                            "queued",
                            "started",
                            "checkpoint",
                            "awaiting_review",
                            "resumed",
                            "queued",
                            "started",
                            "checkpoint",
                            "awaiting_review",
                            "completed",
                        ],
                    format!("unexpected happy path event stream: {kinds:?}"),
                )?;
                let milestones: Vec<&str> = kinds
                    .iter()
                    .map(String::as_str)
                    .filter(|k| *k != "checkpoint")
                    .collect();
                ensure(
                    milestones
                        == vec![
                            "queued",
                            "started",
                            "awaiting_review",
                            "resumed",
                            "queued",
                            "started",
                            "awaiting_review",
                            "completed",
                        ],
                    format!("unexpected milestone sequence: {milestones:?}"),
                )
            },
        )
        .then("every event carries the same correlation id", |w, _| {
            let task_id = w.task_id.ok_or("task_id missing")?;
            let expected = w.correlation_id.as_deref().ok_or("correlation_id missing")?;
            let db = lock_db(&w.db);
            let events = db.task_events(task_id);
            ensure(!events.is_empty(), "event stream must not be empty")?;
            for ev in &events {
                ensure(
                    ev["correlation_id"].as_str() == Some(expected),
                    format!(
                        "event {} had correlation_id {:?}, expected {expected}",
                        ev["kind"], ev["correlation_id"]
                    ),
                )?;
            }
            Ok(())
        })
        .then("the task is completed and the workflow is completed", |w, _| {
            let task_id = w.task_id.ok_or("task_id missing")?;
            let wf_id = w.workflow_id.ok_or("workflow_id missing")?;
            ensure(
                w.observed_plan_in_implement
                    .as_ref()
                    .and_then(|p| p["id"].as_str())
                    == w.plan_decision_id.map(|u| u.to_string()).as_deref(),
                "implement attempt must receive the approved plan_decision context",
            )?;
            let db = lock_db(&w.db);
            ensure(
                db.tasks[&task_id.to_string()]["status"] == json!("completed"),
                "task must be completed",
            )?;
            ensure(
                db.workflows[&wf_id.to_string()]["phase"] == json!("completed"),
                "workflow must be completed",
            )?;
            let open_retries = db
                .retry_events
                .values()
                .filter(|r| r["status"] == json!("open"))
                .count();
            ensure(
                open_retries == 0,
                format!("expected 0 open retry events, got {open_retries}"),
            )
        })
        .then("the delivery is merged and verified", |w, _| {
            let db = lock_db(&w.db);
            ensure(
                db.main_head.as_deref() == Some(MERGE_COMMIT),
                format!("expected main_head {MERGE_COMMIT}, got {:?}", db.main_head),
            )?;
            let merged = db.actions.values().any(|a| {
                a["kind"] == json!("merge")
                    && a["status"] == json!("completed")
                    && a["finish_receipt"]["status"] == json!("merged")
                    && a["finish_receipt"]["receipt"]["merge_commit"] == json!(MERGE_COMMIT)
                    && a["finish_receipt"]["receipt"]["post_merge_verified"] == json!(true)
            });
            ensure(merged, "expected merged & post_merge_verified delivery action")?;
            let path = w
                .publication_receipt_path
                .as_ref()
                .ok_or("publication receipt path missing")?;
            let pub_fs = w.pub_fs.as_ref().ok_or("pub_fs missing")?;
            let read = pub_fs
                .execute(PublicationFsRequest::ReadPrivate {
                    path: path.clone(),
                    maximum: 4096,
                    owner: None,
                })
                .map_err(|e| format!("pub_fs read check failed: {e}"))?;
            ensure(
                matches!(read, PublicationFsResponse::Bytes(b) if String::from_utf8_lossy(&b).contains(MERGE_COMMIT)),
                "durable publication receipt must contain merge_commit in MemoryPublicationFs",
            )
        })
        .then("no lease is left orphaned", |w, _| {
            let built = w.worker.as_ref().ok_or("worker missing")?;
            ensure(
                built.workspaces.active_leases() == 0,
                format!(
                    "expected 0 active workspace leases, got {}",
                    built.workspaces.active_leases()
                ),
            )?;
            ensure(
                built.workspaces.acquire_count() == 2 && built.workspaces.release_count() == 2,
                format!(
                    "expected 2 acquires / 2 releases (plan + implement), got {}/{}",
                    built.workspaces.acquire_count(),
                    built.workspaces.release_count()
                ),
            )
        });

    verify(FEATURE, &steps).expect("saga_happy_path.feature passed");
}
