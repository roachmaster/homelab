//! Saga E2E bindings for features/saga_merge_pin_tooling.feature:
//! composes `forge_repo_tools::boot::register_with` (over `boot::memory` doubles)
//! with `forge_work::work_api::WorkApiService` over the shared `SagaDb`:
//!   (a) stale base revision caught by `pin-check` pre-submit -> no 409;
//!   (b) stale policy digest caught by `pin-check` pre-submit -> no 409;
//!   (c) pull encountering a manual human edit -> `manual-change` / `preserve`;
//!   (d) generated-file conflict -> `generated` / `regenerate-never-hand-merge`.

#[path = "saga_harness.rs"]
mod saga_harness;

use std::sync::Arc;

use forge_core::bootstrap::Registry;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use forge_repo_tools::boot::memory::{MemoryQaDriver, MemoryRepoFs, MemoryRepoProcess};
use forge_repo_tools::boot::{register_with as register_repo_with, Config as RepoBootConfig};
use forge_repo_tools::{
    ConflictAction, ConflictClass, ConflictContext, ConflictScanInput, PinCheckInput,
    PinCheckReport, PinVerdict, RepoToolsService, ScanVerdict,
};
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
use saga_harness::{lock_db, shared_db, submit_task, SharedDb};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_merge_pin_tooling.feature");
const PROJECT: &str = "homelab";
const BASE_V1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_V2: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MERGE_BASE: &str = "0000000000000000000000000000000000000001";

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
        unimplemented!("cancel not exercised in merge/pin tooling saga")
    }

    fn resume(&self, _request: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("resume not exercised in merge/pin tooling saga")
    }

    fn accept(&self, _request: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        unimplemented!("accept not exercised in merge/pin tooling saga")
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

struct World {
    db: SharedDb,
    catalog: Option<Singleton<WorkCatalog>>,
    work_config: Option<WorkApiConfig>,
    repo_fs: MemoryRepoFs,
    repo_proc: MemoryRepoProcess,
    repo_svc: Option<RepoToolsService<MemoryRepoFs, MemoryRepoProcess>>,
    prepared_base: String,
    prepared_digest: String,
    live_main: String,
    live_digest: String,
    dispatch_attempts: usize,
    rejections_409: usize,
    pin_report: Option<PinCheckReport>,
    conflict_ctx: Option<ConflictContext>,
    scan_target_path: Option<String>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            db: shared_db(),
            catalog: None,
            work_config: None,
            repo_fs: MemoryRepoFs::new(),
            repo_proc: MemoryRepoProcess::default(),
            repo_svc: None,
            prepared_base: BASE_V1.to_string(),
            prepared_digest: String::new(),
            live_main: BASE_V1.to_string(),
            live_digest: String::new(),
            dispatch_attempts: 0,
            rejections_409: 0,
            pin_report: None,
            conflict_ctx: None,
            scan_target_path: None,
        }
    }
}

impl World {
    fn assemble(&mut self) -> Result<(), String> {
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
            .register(
                register_repo_with(
                    RepoBootConfig::for_repo_root("/virtual/homelab"),
                    self.repo_fs.clone(),
                    self.repo_proc.clone(),
                    MemoryQaDriver::default(),
                )
                .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?;
        let ((((), _work_mem), work_f), repo_f) = frozen.into_factories();
        self.catalog = Some(Singleton::new(
            work_f.catalog.create().map_err(|e| e.to_string())?,
        ));
        self.repo_svc = Some(repo_f.service.create().map_err(|e| e.to_string())?);

        let cfg = work_config("gpt-5");
        let digest = live_policy_digest(&cfg);
        self.prepared_base = BASE_V1.to_string();
        self.prepared_digest = digest.clone();
        self.live_main = BASE_V1.to_string();
        self.live_digest = digest;
        self.work_config = Some(cfg);
        lock_db(&self.db).main_head = Some(BASE_V1.to_string());
        Ok(())
    }

    fn work_service(&self) -> WorkApiService {
        let config = self.work_config.clone().expect("config assembled");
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

    /// Gate dispatch behind `pin-check`: if `pin-check` reports anything other
    /// than `PinVerdict::Current`, submission is NOT dispatched (preventing a 409).
    fn pre_submit_pin_check(&mut self) -> Result<(), String> {
        let svc = self.repo_svc.as_ref().ok_or("repo service missing")?;
        // Script the read-only `git rev-parse --verify --quiet origin/main^{commit}` response.
        self.repo_proc
            .push_response(0, format!("{}\n", self.live_main).as_bytes(), b"");
        let input = PinCheckInput::with_main_ref(
            &self.prepared_base,
            "origin/main",
            &self.live_digest,
            &self.prepared_digest,
            0,
        )
        .map_err(|e| e.to_string())?;
        let report = svc.pin_check(&input).map_err(|e| e.to_string())?;
        if report.verdict == PinVerdict::Current {
            // Only dispatch when pins are verified current.
            self.dispatch_attempts += 1;
            let req_id = "pin-gated-submit-1";
            let body = json!({
                "kind": "work_submit",
                "request_id": req_id,
                "project_alias": PROJECT,
                "base_revision": self.prepared_base,
                "mode": "plan",
                "agent_profile": "codex-author",
                "prompt": "Submit only on current pins",
                "acceptance_criteria": "Admitted cleanly",
                "idempotency_key": "pin-gated-idem-1",
                "workflow_policy_digest": self.prepared_digest,
            });
            let cmd = decode(WorkDestination::Submit, req_id, &body).map_err(|e| e.to_string())?;
            let res = self
                .work_service()
                .dispatch(WorkDestination::Submit, req_id, cmd, None);
            if matches!(res, Err(WorkError::Rejected { status: 409, .. })) {
                self.rejections_409 += 1;
            }
        }
        self.pin_report = Some(report);
        Ok(())
    }
}

#[test]
fn saga_merge_pin_tooling_feature() {
    let steps = Steps::<World>::new()
        .given(
            "the saga harness can assemble work admission and repo tools from boot memory doubles",
            |w, _| w.assemble(),
        )
        .given(
            "main can advance past the task base revision before submission",
            |w, _| {
                w.live_main = BASE_V2.to_string();
                lock_db(&w.db).main_head = Some(BASE_V2.to_string());
                Ok(())
            },
        )
        .given(
            "the live workflow policy digest can rotate past the recipe digest before submission",
            |w, _| {
                let rotated = work_config("gpt-5-rotated");
                let rotated_digest = live_policy_digest(&rotated);
                ensure(
                    rotated_digest != w.prepared_digest,
                    "rotated workflow policy digest must differ from prepared digest",
                )?;
                w.live_digest = rotated_digest;
                w.work_config = Some(rotated);
                Ok(())
            },
        )
        .given(
            "a pull candidate can conflict with a manual human edit on main",
            |w, _| {
                let path = "src/rust/runtime/forge-work/src/policy.rs";
                w.scan_target_path = Some(path.to_string());
                w.repo_proc
                    .push_response(0, format!("{MERGE_BASE}\n").as_bytes(), b"");
                w.repo_proc
                    .push_response(1, format!("deadbeef\n{path}\n").as_bytes(), b"");
                w.repo_proc.push_response(
                    0,
                    format!("{BASE_V2}\x1fLeonardo Rocha\x1fleo@homelab\x1fPreserve manual policy tweak\n")
                        .as_bytes(),
                    b"",
                );
                Ok(())
            },
        )
        .given(
            "a pull candidate can conflict on a generated asset file",
            |w, _| {
                let path = "src/rust/applications/forge-portal-web/assets/app.js";
                w.scan_target_path = Some(path.to_string());
                w.repo_proc
                    .push_response(0, format!("{MERGE_BASE}\n").as_bytes(), b"");
                w.repo_proc
                    .push_response(1, format!("deadbeef\n{path}\n").as_bytes(), b"");
                w.repo_proc.push_response(
                    0,
                    format!("{BASE_V2}\x1fforge-bot\x1fbot@forge\x1fRegenerate web bundle\n")
                        .as_bytes(),
                    b"",
                );
                Ok(())
            },
        )
        .when(
            "pin check inspects the prepared submission pins against the live main ref",
            |w, _| w.pre_submit_pin_check(),
        )
        .when("conflict scan inspects the base and candidate pair", |w, _| {
            let svc = w.repo_svc.as_ref().ok_or("repo service missing")?;
            let input =
                ConflictScanInput::new("origin/main", "feature/agy").map_err(|e| e.to_string())?;
            let ctx = svc.conflict_scan(&input).map_err(|e| e.to_string())?;
            w.conflict_ctx = Some(ctx);
            Ok(())
        })
        .then(
            "the pin verdict is stale base with old and new revisions",
            |w, _| {
                let report = w.pin_report.as_ref().ok_or("pin report missing")?;
                ensure(
                    report.verdict == PinVerdict::StaleBase,
                    format!("expected stale-base, got {:?}", report.verdict),
                )?;
                let drift = report
                    .base_revision
                    .as_ref()
                    .ok_or("missing base_revision drift")?;
                ensure(
                    drift.old == BASE_V1 && drift.new == BASE_V2,
                    format!("expected {BASE_V1} -> {BASE_V2}, got {drift:?}"),
                )?;
                ensure(
                    report.policy_digest.is_none(),
                    "policy_digest should not be marked stale",
                )
            },
        )
        .then(
            "the pin verdict is stale digest with old and new policy digests",
            |w, _| {
                let report = w.pin_report.as_ref().ok_or("pin report missing")?;
                ensure(
                    report.verdict == PinVerdict::StaleDigest,
                    format!("expected stale-digest, got {:?}", report.verdict),
                )?;
                let drift = report
                    .policy_digest
                    .as_ref()
                    .ok_or("missing policy_digest drift")?;
                ensure(
                    drift.old == w.prepared_digest && drift.new == w.live_digest,
                    format!("unexpected policy_digest drift: {drift:?}"),
                )?;
                ensure(
                    report.base_revision.is_none(),
                    "base_revision should not be marked stale",
                )
            },
        )
        .then(
            "zero submission dispatches occur and zero 409 rejections are recorded in the shared store",
            |w, _| {
                ensure(
                    w.dispatch_attempts == 0,
                    format!(
                        "stale submission should not be dispatched, got {} attempts",
                        w.dispatch_attempts
                    ),
                )?;
                ensure(
                    w.rejections_409 == 0,
                    format!("expected zero 409 rejections, got {}", w.rejections_409),
                )?;
                let db = lock_db(&w.db);
                ensure(
                    db.tasks.is_empty() && db.events.is_empty(),
                    "shared store must have 0 tasks and 0 events when pin-check catches staleness pre-submit",
                )
            },
        )
        .then(
            "the conflict context classifies the file as manual change with action preserve and human edit evidence",
            |w, _| {
                let ctx = w.conflict_ctx.as_ref().ok_or("conflict context missing")?;
                let expected_path = w.scan_target_path.as_deref().ok_or("target path missing")?;
                ensure(
                    ctx.verdict == ScanVerdict::MechanicallyResolvable,
                    format!("expected mechanically-resolvable, got {:?}", ctx.verdict),
                )?;
                ensure(
                    ctx.conflicts.len() == 1,
                    format!("expected 1 conflict, got {}", ctx.conflicts.len()),
                )?;
                let c = &ctx.conflicts[0];
                ensure(c.path == expected_path, format!("unexpected path {}", c.path))?;
                ensure(
                    c.class == ConflictClass::ManualChange,
                    format!("expected manual-change, got {:?}", c.class),
                )?;
                ensure(
                    c.action == ConflictAction::Preserve,
                    format!("expected preserve, got {:?}", c.action),
                )?;
                ensure(
                    c.evidence
                        .last_human_edit
                        .as_ref()
                        .map(|e| e.author.as_str())
                        == Some("Leonardo Rocha"),
                    format!("missing human edit evidence: {:?}", c.evidence),
                )
            },
        )
        .then(
            "the conflict context classifies the file as generated with action regenerate never hand merge and generator evidence",
            |w, _| {
                let ctx = w.conflict_ctx.as_ref().ok_or("conflict context missing")?;
                let expected_path = w.scan_target_path.as_deref().ok_or("target path missing")?;
                ensure(
                    ctx.verdict == ScanVerdict::MechanicallyResolvable,
                    format!("expected mechanically-resolvable, got {:?}", ctx.verdict),
                )?;
                ensure(
                    ctx.conflicts.len() == 1,
                    format!("expected 1 conflict, got {}", ctx.conflicts.len()),
                )?;
                let c = &ctx.conflicts[0];
                ensure(c.path == expected_path, format!("unexpected path {}", c.path))?;
                ensure(
                    c.class == ConflictClass::Generated,
                    format!("expected generated, got {:?}", c.class),
                )?;
                ensure(
                    c.action == ConflictAction::RegenerateNeverHandMerge,
                    format!("expected regenerate-never-hand-merge, got {:?}", c.action),
                )?;
                ensure(
                    c.evidence.generator.as_deref() == Some("forge-repo ui build"),
                    format!("unexpected generator evidence: {:?}", c.evidence),
                )
            },
        )
        .then(
            "zero filesystem mutations occur during the read-only scan",
            |w, _| {
                ensure(
                    w.repo_fs.call_count() == 0,
                    format!(
                        "read-only conflict-scan must perform 0 fs calls, got {}",
                        w.repo_fs.call_count()
                    ),
                )
            },
        );

    verify(FEATURE, &steps).expect("saga_merge_pin_tooling.feature passed");
}
