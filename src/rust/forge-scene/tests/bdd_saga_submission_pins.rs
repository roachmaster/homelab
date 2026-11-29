//! Bindings for features/saga_submission_pins.feature:
//! drives the real `forge_work::work_api::WorkApiService` submission path
//! (`decode` -> `WorkApiConfig::workflow_snapshot` -> `WorkBridge` ->
//! `WorkAdmissionPort::submit`) over `saga_harness::SagaDb` and `forge_work::boot`
//! memory doubles.

#[path = "saga_harness.rs"]
mod saga_harness;

use std::sync::{Arc, Mutex};

use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::boot::memory::{
    register as register_work_memory, FakeCatalog, MemorySeed, StubPorts,
};
use forge_work::boot::{register as register_work_boot, Config as WorkBootConfig};
use forge_work::port_admission::WorkAdmissionPort;
use forge_work::work_api::{
    decode, failed, NoPolicyIdentity, WorkApiService, WorkCatalogPort, WorkDestination,
};
use forge_work::work_config::{native_policy_matches, parse_work_config, WorkApiConfig};
use forge_work::work_error::WorkError;
use forge_work::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use forge_work::work_types::{ControlOutcome, PolicyIdentity};
use forge_work::WorkCatalog;
use saga_harness::{submit_task, SagaDb};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_submission_pins.feature");
const PROJECT: &str = "homelab";
const BASE_V1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_V2: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct SagaCatalogPort;

impl WorkCatalogPort for SagaCatalogPort {
    fn catalog(&self, _config: &WorkApiConfig) -> Result<Value, WorkError> {
        Ok(json!({"projects": [PROJECT], "profiles": ["codex-author", "codex-reviewer"]}))
    }
}

struct SagaAdmissionPort {
    db: Arc<Mutex<SagaDb>>,
}

impl WorkAdmissionPort for SagaAdmissionPort {
    fn submit(&self, request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
        let mut db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        submit_task(&mut db, request)
    }

    fn cancel(&self, _request: &CancelRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("cancel not exercised in submission_pins")
    }

    fn resume(&self, _request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("resume not exercised in submission_pins")
    }

    fn accept(&self, _request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("accept not exercised in submission_pins")
    }

    fn policy_identity(
        &self,
        _project_alias: &str,
        kind: &str,
        snapshot: &Value,
    ) -> Result<PolicyIdentity, WorkError> {
        let digest = snapshot["policy_digest"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        Ok(PolicyIdentity {
            kind: kind.to_string(),
            digest,
        })
    }

    fn policy_drifted(&self, workflow_id: Uuid, snapshot: &Value) -> Result<bool, WorkError> {
        let db = self.db.lock().unwrap_or_else(|p| p.into_inner());
        let Some(wf) = db.workflows.get(&workflow_id.to_string()) else {
            return Ok(false);
        };
        Ok(wf["policy_digest"] != snapshot["policy_digest"])
    }
}

fn work_config(reviewer_model: &str) -> WorkApiConfig {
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
                "model": reviewer_model,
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

fn is_result_mismatch(err: &WorkError) -> bool {
    let (status, _) = failed(None, err);
    status == 409
        && matches!(
            err,
            WorkError::Rejected { status: 409, code }
                if code == "result_mismatch" || code.starts_with("result_mismatch:")
        )
}

struct World {
    db: Arc<Mutex<SagaDb>>,
    catalog: Option<Singleton<WorkCatalog>>,
    config: Option<WorkApiConfig>,
    pinned_base: String,
    pinned_digest: String,
    request_counter: u64,
    prior_request_id: Option<String>,
    result: Option<Result<(u16, Value), WorkError>>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            db: Arc::new(Mutex::new(SagaDb::default())),
            catalog: None,
            config: None,
            pinned_base: BASE_V1.to_string(),
            pinned_digest: String::new(),
            request_counter: 0,
            prior_request_id: None,
            result: None,
        }
    }
}

impl World {
    fn assemble_boot(&mut self) -> Result<(), String> {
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
        let catalog = Singleton::new(work_f.catalog.create().map_err(|e| e.to_string())?);
        self.catalog = Some(catalog);

        let cfg = work_config("gpt-5");
        self.pinned_digest = live_policy_digest(&cfg);
        self.pinned_base = BASE_V1.to_string();
        self.config = Some(cfg);
        self.db.lock().unwrap().main_head = Some(BASE_V1.to_string());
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
            db: Arc::clone(&self.db),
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

    fn present_submission(&mut self) -> Result<(), String> {
        self.request_counter += 1;
        let req_id = format!("req-pin-{}", self.request_counter);
        let idem_key = format!("idem-pin-{}", self.request_counter);
        let body = json!({
            "kind": "work_submit",
            "request_id": req_id,
            "project_alias": PROJECT,
            "base_revision": self.pinned_base,
            "mode": "plan",
            "agent_profile": "codex-author",
            "prompt": "Verify live submission pins",
            "acceptance_criteria": "Admitted only on current pins",
            "idempotency_key": idem_key,
            "workflow_policy_digest": self.pinned_digest,
        });
        let command = decode(WorkDestination::Submit, &req_id, &body).map_err(|e| e.to_string())?;
        let service = self.service();
        self.result = Some(service.dispatch(WorkDestination::Submit, &req_id, command, None));
        Ok(())
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the saga harness can assemble an in-memory Forge from boot memory doubles",
            |w: &mut World, _| w.assemble_boot(),
        )
        .given(
            "main can advance past the base revision a new submission pins",
            |w: &mut World, _| {
                w.db.lock().unwrap().main_head = Some(BASE_V2.to_string());
                Ok(())
            },
        )
        .given(
            "the policy digest can rotate after a submission is prepared",
            |w: &mut World, _| {
                let rotated = work_config("gpt-5-rotated");
                let rotated_digest = live_policy_digest(&rotated);
                ensure(
                    rotated_digest != w.pinned_digest,
                    "rotated policy digest must differ from prepared digest",
                )?;
                w.config = Some(rotated);
                Ok(())
            },
        )
        .given(
            "a submission can be rejected on a stale pin",
            |w: &mut World, _| {
                w.db.lock().unwrap().main_head = Some(BASE_V2.to_string());
                let rotated = work_config("gpt-5-rotated");
                w.config = Some(rotated);
                w.present_submission()?;
                match w.result.as_ref() {
                    Some(Err(err)) if is_result_mismatch(err) => {
                        w.prior_request_id = Some(format!("req-pin-{}", w.request_counter));
                        ensure(
                            w.db.lock().unwrap().events.is_empty(),
                            "stale pin rejection must write zero events",
                        )
                    }
                    other => Err(format!("expected 409 result_mismatch, got {other:?}")),
                }
            },
        )
        .when("the submission is presented", |w: &mut World, _| {
            w.present_submission()
        })
        .when(
            "the submission is refreshed to the current base and digest and presented again",
            |w: &mut World, _| {
                let live_base =
                    w.db.lock()
                        .unwrap()
                        .main_head
                        .clone()
                        .ok_or("main_head missing")?;
                let live_digest = live_policy_digest(w.config.as_ref().ok_or("config missing")?);
                w.pinned_base = live_base;
                w.pinned_digest = live_digest;
                w.present_submission()
            },
        )
        .then(
            "the submission is rejected as a result mismatch",
            |w: &mut World, _| match w.result.as_ref() {
                Some(Err(err)) => ensure(
                    is_result_mismatch(err),
                    format!("expected 409 result_mismatch, got {err:?}"),
                ),
                other => Err(format!("expected 409 result_mismatch, got {other:?}")),
            },
        )
        .then("the event stream is empty", |w: &mut World, _| {
            let db = w.db.lock().unwrap();
            ensure(
                db.events.is_empty(),
                format!("expected 0 events, found {}", db.events.len()),
            )?;
            ensure(
                db.tasks.is_empty(),
                format!("expected 0 tasks, found {}", db.tasks.len()),
            )
        })
        .then("the submission is admitted", |w: &mut World, _| {
            match w.result.as_ref() {
                Some(Ok((status, body))) => {
                    ensure(*status == 202, format!("expected 202, got {status}"))?;
                    ensure(
                        body["event"]["kind"] == json!("work_submitted"),
                        format!("unexpected event kind: {}", body["event"]["kind"]),
                    )?;
                    ensure(
                        body["event"]["status"] == json!("queued"),
                        format!("unexpected status: {}", body["event"]["status"]),
                    )
                }
                other => Err(format!("expected admitted submission, got {other:?}")),
            }
        })
        .then(
            "the event stream shows queued with a fresh correlation id",
            |w: &mut World, _| {
                let db = w.db.lock().unwrap();
                ensure(
                    db.events.len() == 1,
                    format!("expected 1 event, found {}", db.events.len()),
                )?;
                let ev = &db.events[0];
                ensure(
                    ev["kind"] == json!("queued"),
                    format!("expected queued event, got {}", ev["kind"]),
                )?;
                let corr = ev["payload"]["correlation_id"]
                    .as_str()
                    .ok_or("missing correlation_id on queued event")?;
                let parsed = Uuid::parse_str(corr).map_err(|e| format!("invalid uuid: {e}"))?;
                ensure(!parsed.is_nil(), "correlation_id must be non-nil")?;
                if let Some(Ok((_, body))) = w.result.as_ref() {
                    ensure(
                        body["event"]["task_id"] == ev["task_id"],
                        "response task_id did not match queued event",
                    )?;
                }
                let task_id = ev["task_id"].as_str().ok_or("missing task_id on event")?;
                let task = db
                    .tasks
                    .get(task_id)
                    .ok_or("admitted task missing in store")?;
                ensure(
                    task["correlation_id"] == json!(corr),
                    "task correlation_id did not match queued event",
                )?;
                if let Some(prior) = &w.prior_request_id {
                    ensure(corr != prior, "correlation_id was not fresh")?;
                }
                Ok(())
            },
        )
}

#[test]
fn saga_submission_pins_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("saga_submission_pins.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 3);
}
