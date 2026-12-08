//! Saga E2E bindings for features/saga_merge_pin_gen2.feature (Generation 2):
//! composes `forge_repo_tools::boot::register_with` (over `boot::memory` doubles),
//! `forge_ci_common::boot::register_with` (over `boot::memory` doubles), and the
//! shared `saga_harness::SagaDb` for all four lived-incident scenarios:
//!   1. M27 pin-duplication incident: `pin-refresh` replaces pins 1:1, caller
//!      appends the emitted JSON audit record to `SagaDb.events` under the task's
//!      `correlation_id`, and a second refresh in the same generation is refused
//!      (`generation-limit-exceeded`, exit code 2) with 0 extra git/FS calls.
//!   2. Manual-change pull + Jenkins `reconciliation-needed`: Jenkins memory double
//!      returns `reconciliation-needed`, caller supplies `CiReconciliationSignal::ReconciliationNeeded`
//!      to `merge-orchestrate`, manual edit is preserved and reconciled (`exit 0`).
//!   3. Generated-file conflict resolved by regeneration (`forge-repo ui build`,
//!      staged cleanly, `exit 0`).
//!   4. `SharedSemantic` conflict exits with `status: "needs-decision"` (`exit 3`),
//!      populated `DecisionPayload`, and 0 mutating process/FS calls.

#[path = "saga_harness.rs"]
mod saga_harness;

use forge_ci_common::boot::memory::{MemoryJenkinsFs, StubConnection, StubTransport};
use forge_ci_common::boot::{
    register_with as register_jenkins_with, Config as JenkinsBootConfig, DispatchIoRequest,
};
use forge_ci_common::{Config as JenkinsClientConfig, Credentials as JenkinsCredentials};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_repo_tools::boot::memory::{MemoryQaDriver, MemoryRepoFs, MemoryRepoProcess};
use forge_repo_tools::boot::{register_with as register_repo_with, Config as RepoBootConfig};
use forge_repo_tools::{
    CiReconciliationSignal, ConflictScanInput, GateSpec, MainTipSource, MergeOrchestrateInput,
    MergeOrchestrateReport, MergeOrchestrateStatus, MergeStep, PinRefreshActor, PinRefreshInput,
    PinRefreshRefusal, PinRefreshReport, PinRefreshStatus, RepoToolsService,
};
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::work_actors::{Actor, ActorKind};
use saga_harness::{lock_db, record_event, shared_db, SharedDb};
use serde_json::{json, Value};
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/saga_merge_pin_gen2.feature");
const PROJECT: &str = "homelab";
const BASE_OLD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const BASE_NEW: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const CAND_OLD: &str = "cccccccccccccccccccccccccccccccccccccccc";
const CAND_NEW: &str = "dddddddddddddddddddddddddddddddddddddddd";
const TREE_OK: &str = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
const MERGE_BASE: &str = "0000000000000000000000000000000000000001";

fn digest(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

struct World {
    db: SharedDb,
    repo_fs: MemoryRepoFs,
    repo_proc: MemoryRepoProcess,
    repo_svc: Option<RepoToolsService<MemoryRepoFs, MemoryRepoProcess>>,
    jenkins_signal: Option<CiReconciliationSignal>,
    task_id: Uuid,
    correlation_id: String,
    first_refresh: Option<PinRefreshReport>,
    second_refresh: Option<PinRefreshReport>,
    proc_calls_after_first_refresh: usize,
    fs_calls_after_first_refresh: usize,
    orchestrate_report: Option<MergeOrchestrateReport>,
    target_path: Option<String>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            db: shared_db(),
            repo_fs: MemoryRepoFs::new(),
            repo_proc: MemoryRepoProcess::default(),
            repo_svc: None,
            jenkins_signal: None,
            task_id: Uuid::new_v4(),
            correlation_id: Uuid::new_v4().to_string(),
            first_refresh: None,
            second_refresh: None,
            proc_calls_after_first_refresh: 0,
            fs_calls_after_first_refresh: 0,
            orchestrate_report: None,
            target_path: None,
        }
    }
}

impl World {
    fn assemble(&mut self) -> Result<(), String> {
        let j_cfg = JenkinsBootConfig::new(
            JenkinsClientConfig::new("http://127.0.0.1:18084").map_err(|e| e.to_string())?,
            JenkinsCredentials::new("jenkins-bot", "token-123").map_err(|e| e.to_string())?,
        );
        let j_transport = StubTransport::json(
            200,
            r#"{"status":"reconciliation-needed","stage":"merge-gate"}"#,
            Some("2.492"),
        );
        let j_emitter = StubConnection::ok(
            200,
            br#"{"ci_signal":"reconciliation-needed","reason":"manual edit on main"}"#,
        );
        let j_fs = MemoryJenkinsFs::new();

        let frozen = Registry::new()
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
            .register(
                register_jenkins_with(j_cfg, j_transport, j_emitter, j_fs)
                    .map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?
            .freeze()
            .map_err(|e| e.to_string())?;
        let (((), repo_f), jenkins_f) = frozen.into_factories();
        self.repo_svc = Some(repo_f.service.create().map_err(|e| e.to_string())?);

        // Query the Jenkins memory double to prove signal crosses the caller boundary
        // cleanly without forge-repo-tools depending on forge-ci-common.
        let emitter = jenkins_f.emitter.create().map_err(|e| e.to_string())?;
        let resp = emitter
            .execute(DispatchIoRequest {
                path: "/job/homelab-pr/lastBuild/api/json".into(),
                body: Vec::new(),
                headers: Vec::new(),
            })
            .map_err(|e| e.to_string())?;
        let body: Value = serde_json::from_slice(&resp.body).map_err(|e| e.to_string())?;
        if let Some(sig) = body["ci_signal"].as_str() {
            self.jenkins_signal =
                Some(CiReconciliationSignal::parse(sig).map_err(|e| e.to_string())?);
        }
        Ok(())
    }
}

#[test]
fn saga_merge_pin_gen2_feature() {
    let steps = Steps::<World>::new()
        .given(
            "the saga harness can assemble repo tools and Jenkins memory doubles over the shared store",
            |w, _| w.assemble(),
        )
        .given(
            "a queued task can carry stale base revision and policy digest pins at generation zero",
            |w, _| {
                let mut db = lock_db(&w.db);
                db.main_head = Some(BASE_NEW.to_string());
                db.tasks.insert(
                    w.task_id.to_string(),
                    json!({
                        "id": w.task_id.to_string(),
                        "task_id": w.task_id.to_string(),
                        "correlation_id": w.correlation_id,
                        "project_alias": PROJECT,
                        "base_revision": BASE_OLD,
                        "recipe_digest": digest('1'),
                        "pins": [
                            {"kind": "base_revision", "value": BASE_OLD},
                            {"kind": "policy_digest", "value": digest('1')},
                        ],
                        "generation_count": 0,
                        "status": "queued",
                        "revision": 1,
                    }),
                );
                record_event(
                    &mut db,
                    PROJECT,
                    w.task_id,
                    "queued",
                    json!({
                        "correlation_id": w.correlation_id,
                        "base_revision": BASE_OLD,
                        "recipe_digest": digest('1'),
                        "revision": 1,
                    }),
                    &Actor::new(ActorKind::Operator, "leonardo"),
                    None,
                    None,
                    true,
                );
                // Script isolated-worktree happy pin-refresh sequence on MemoryRepoProcess.
                w.repo_proc.push_response(0, b"", b""); // git status --porcelain
                w.repo_proc
                    .push_response(0, format!("{CAND_OLD}\n").as_bytes(), b""); // rev-parse candidate
                w.repo_proc
                    .push_response(0, format!("{TREE_OK}\n").as_bytes(), b""); // merge-tree expected_tree
                w.repo_proc.push_response(0, b"", b""); // worktree add --detach
                w.repo_proc.push_response(0, b"", b""); // rebase --onto in worktree
                w.repo_proc
                    .push_response(0, format!("{CAND_NEW}\n").as_bytes(), b""); // new_commit
                w.repo_proc
                    .push_response(0, format!("{TREE_OK}\n").as_bytes(), b""); // actual_tree == expected_tree
                w.repo_proc.push_response(0, b"all gates ok\n", b""); // gate exits 0
                w.repo_proc.push_response(0, b"", b""); // update-ref CAS
                w.repo_proc.push_response(0, b"", b""); // worktree remove --force
                Ok(())
            },
        )
        .given(
            "a pull can conflict with a manual human edit while Jenkins reports reconciliation needed",
            |w, _| {
                let path = "src/rust/runtime/forge-work/src/policy.rs";
                w.target_path = Some(path.to_string());
                ensure(
                    w.jenkins_signal == Some(CiReconciliationSignal::ReconciliationNeeded),
                    "Jenkins memory double must signal reconciliation-needed",
                )?;
                // 1. Read-only conflict-scan sequence.
                w.repo_proc
                    .push_response(0, format!("{MERGE_BASE}\n").as_bytes(), b"");
                w.repo_proc
                    .push_response(1, format!("deadbeef\n{path}\n").as_bytes(), b"");
                w.repo_proc.push_response(
                    0,
                    format!("{BASE_NEW}\x1fLeonardo Rocha\x1fleo@homelab\x1fManual hotfix\n")
                        .as_bytes(),
                    b"",
                );
                // 2. Orchestration steps: status --porcelain, PreserveManual (checkout), Reconcile (diff --quiet).
                w.repo_proc.push_response(0, b"", b"");
                w.repo_proc.push_response(0, b"", b"");
                w.repo_proc.push_response(0, b"", b"");
                Ok(())
            },
        )
        .given(
            "a pull can conflict on a generated web asset file",
            |w, _| {
                let path = "src/rust/applications/forge-portal-web/assets/app.js";
                w.target_path = Some(path.to_string());
                // 1. Read-only conflict-scan sequence.
                w.repo_proc
                    .push_response(0, format!("{MERGE_BASE}\n").as_bytes(), b"");
                w.repo_proc
                    .push_response(1, format!("deadbeef\n{path}\n").as_bytes(), b"");
                w.repo_proc.push_response(
                    0,
                    format!("{BASE_NEW}\x1fforge-bot\x1fbot@forge\x1fRebuild web assets\n")
                        .as_bytes(),
                    b"",
                );
                // 2. Orchestration steps: status --porcelain, generator (`forge-repo ui build`), `git add`.
                w.repo_proc.push_response(0, b"", b"");
                w.repo_proc.push_response(0, b"ASSETS built\n", b"");
                w.repo_proc.push_response(0, b"", b"");
                Ok(())
            },
        )
        .given(
            "a pull can hit a shared semantic conflict on core logic",
            |w, _| {
                let path = "src/rust/runtime/forge-work/src/router.rs";
                w.target_path = Some(path.to_string());
                // Read-only conflict-scan ONLY (bot edit on shared unowned file -> SharedSemantic).
                w.repo_proc
                    .push_response(0, format!("{MERGE_BASE}\n").as_bytes(), b"");
                w.repo_proc
                    .push_response(1, format!("deadbeef\n{path}\n").as_bytes(), b"");
                w.repo_proc.push_response(
                    0,
                    format!("{BASE_NEW}\x1fcodex-worker\x1fcodex@forge\x1fChange routing logic\n")
                        .as_bytes(),
                    b"",
                );
                Ok(())
            },
        )
        .when(
            "pin refresh runs once with a passing gate and the caller records the audit event on the shared store",
            |w, _| {
                let svc = w.repo_svc.as_ref().ok_or("repo service missing")?;
                let input = PinRefreshInput {
                    task_base_revision: BASE_OLD.to_string(),
                    main_tip: MainTipSource::Explicit {
                        sha: BASE_NEW.to_string(),
                    },
                    candidate: "feature/agy".into(),
                    workflow_policy_digest: digest('2'),
                    recipe_policy_digest: digest('1'),
                    generation_count: 0,
                    actor: PinRefreshActor::new("operator", "leonardo"),
                    gates: vec![GateSpec::new(
                        "repo-guards",
                        "forge-repo",
                        vec!["check-deps".into()],
                    )],
                };
                let report = svc.pin_refresh(&input).map_err(|e| e.to_string())?;
                ensure(
                    report.status == PinRefreshStatus::Refreshed && report.exit_code() == 0,
                    format!("expected first refresh to succeed, got {report:?}"),
                )?;
                let audit = report
                    .audit_record
                    .as_ref()
                    .ok_or("missing audit_record on refreshed report")?;

                // Caller replaces pins 1:1 (fixing M27 duplication) and appends JSON audit record.
                let audit_json = serde_json::to_value(audit).map_err(|e| e.to_string())?;
                let mut db = lock_db(&w.db);
                if let Some(task) = db.tasks.get_mut(&w.task_id.to_string()) {
                    task["base_revision"] = json!(audit.new_base);
                    task["recipe_digest"] = json!(audit.new_policy_digest);
                    task["generation_count"] = json!(audit.generation_count);
                    task["pins"] = json!([
                        {"kind": "base_revision", "value": audit.new_base},
                        {"kind": "policy_digest", "value": audit.new_policy_digest},
                    ]);
                }
                record_event(
                    &mut db,
                    PROJECT,
                    w.task_id,
                    &audit.event_kind,
                    audit_json,
                    &Actor::new(ActorKind::Operator, &audit.actor.id),
                    None,
                    None,
                    false,
                );
                w.proc_calls_after_first_refresh = w.repo_proc.call_count();
                w.fs_calls_after_first_refresh = w.repo_fs.call_count();
                w.first_refresh = Some(report);
                Ok(())
            },
        )
        .when(
            "a second pin refresh is attempted in the same generation",
            |w, _| {
                let svc = w.repo_svc.as_ref().ok_or("repo service missing")?;
                let current_gen = lock_db(&w.db).tasks[&w.task_id.to_string()]["generation_count"]
                    .as_u64()
                    .unwrap_or(1) as u32;
                let second_in = PinRefreshInput {
                    task_base_revision: BASE_NEW.to_string(),
                    main_tip: MainTipSource::Explicit {
                        sha: "ffffffffffffffffffffffffffffffffffffffff".into(),
                    },
                    candidate: "feature/agy".into(),
                    workflow_policy_digest: digest('3'),
                    recipe_policy_digest: digest('2'),
                    generation_count: current_gen,
                    actor: PinRefreshActor::new("operator", "leonardo"),
                    gates: vec![GateSpec::new(
                        "repo-guards",
                        "forge-repo",
                        vec!["check-deps".into()],
                    )],
                };
                let report = svc.pin_refresh(&second_in).map_err(|e| e.to_string())?;
                w.second_refresh = Some(report);
                Ok(())
            },
        )
        .when(
            "merge orchestrate runs with the explicit reconciliation signal",
            |w, _| {
                let svc = w.repo_svc.as_ref().ok_or("repo service missing")?;
                let scan = ConflictScanInput::new("origin/main", "feature/agy")
                    .map_err(|e| e.to_string())?;
                let mut input = MergeOrchestrateInput::new(scan).map_err(|e| e.to_string())?;
                input.ci_signal = w.jenkins_signal;
                let report = svc.merge_orchestrate(&input).map_err(|e| e.to_string())?;
                w.orchestrate_report = Some(report);
                Ok(())
            },
        )
        .when(
            "merge orchestrate runs for the generated file conflict",
            |w, _| {
                let svc = w.repo_svc.as_ref().ok_or("repo service missing")?;
                let scan = ConflictScanInput::new("origin/main", "feature/agy")
                    .map_err(|e| e.to_string())?;
                let input = MergeOrchestrateInput::new(scan).map_err(|e| e.to_string())?;
                let report = svc.merge_orchestrate(&input).map_err(|e| e.to_string())?;
                w.orchestrate_report = Some(report);
                Ok(())
            },
        )
        .when(
            "merge orchestrate runs for the semantic conflict",
            |w, _| {
                let svc = w.repo_svc.as_ref().ok_or("repo service missing")?;
                let scan = ConflictScanInput::new("origin/main", "feature/agy")
                    .map_err(|e| e.to_string())?;
                let input = MergeOrchestrateInput::new(scan).map_err(|e| e.to_string())?;
                let report = svc.merge_orchestrate(&input).map_err(|e| e.to_string())?;
                w.orchestrate_report = Some(report);
                Ok(())
            },
        )
        .then(
            "the task carries the new base revision and policy digest once without duplicated pin entries",
            |w, _| {
                let db = lock_db(&w.db);
                let task = &db.tasks[&w.task_id.to_string()];
                ensure(
                    task["base_revision"] == json!(BASE_NEW),
                    format!("expected replaced base_revision {BASE_NEW}, got {}", task["base_revision"]),
                )?;
                ensure(
                    task["recipe_digest"] == json!(digest('2')),
                    "expected replaced policy digest",
                )?;
                let pins = task["pins"].as_array().ok_or("pins missing")?;
                ensure(
                    pins.len() == 2,
                    format!("M27 regression: expected exactly 2 pins (1:1 replacement), got {}", pins.len()),
                )?;
                ensure(
                    pins.iter().filter(|p| p["kind"] == json!("base_revision")).count() == 1
                        && pins.iter().filter(|p| p["kind"] == json!("policy_digest")).count() == 1,
                    "pin kinds must never be duplicated",
                )
            },
        )
        .then(
            "the audit checkpoint event is recorded under the task correlation id with verified gate evidence",
            |w, _| {
                let db = lock_db(&w.db);
                let events = db.task_events(w.task_id);
                ensure(
                    db.event_kinds(w.task_id) == vec!["queued", "checkpoint"],
                    format!("unexpected events: {:?}", db.event_kinds(w.task_id)),
                )?;
                for ev in &events {
                    ensure(
                        ev["correlation_id"] == json!(w.correlation_id),
                        "all events must share the task correlation_id",
                    )?;
                }
                let audit = &events[1]["payload"];
                ensure(
                    audit["stage"] == json!("pin_refreshed")
                        && audit["old_base"] == json!(BASE_OLD)
                        && audit["new_base"] == json!(BASE_NEW)
                        && audit["candidate"]["content_preserved"] == json!(true)
                        && audit["gate_evidence"][0]["exit_code"] == json!(0),
                    format!("incomplete audit checkpoint event: {audit}"),
                )
            },
        )
        .then(
            "the second refresh is refused with generation limit exceeded and zero extra git mutations",
            |w, _| {
                let second = w.second_refresh.as_ref().ok_or("second refresh missing")?;
                ensure(
                    second.status == PinRefreshStatus::Refused
                        && second.refusal == Some(PinRefreshRefusal::GenerationLimitExceeded)
                        && second.exit_code() == 2,
                    format!("expected generation-limit-exceeded refusal (exit 2), got {second:?}"),
                )?;
                ensure(
                    w.repo_proc.call_count() == w.proc_calls_after_first_refresh
                        && w.repo_fs.call_count() == w.fs_calls_after_first_refresh,
                    "second refresh refusal must perform zero extra git or fs calls",
                )
            },
        )
        .then(
            "the orchestration finishes in reconciled status with exit code zero",
            |w, _| {
                let rep = w.orchestrate_report.as_ref().ok_or("report missing")?;
                ensure(
                    rep.status == MergeOrchestrateStatus::Reconciled && rep.exit_code() == 0,
                    format!("expected Reconciled (exit 0), got {:?}", rep.status),
                )?;
                ensure(
                    rep.plan
                        .steps
                        .iter()
                        .any(|s| matches!(s, MergeStep::Reconcile { .. })),
                    "MergePlan must include Reconcile branch on reconciliation-needed signal",
                )
            },
        )
        .then(
            "the manual human edit is preserved from the base branch without being overwritten",
            |w, _| {
                let path = w.target_path.as_deref().ok_or("target path missing")?;
                let calls = w.repo_proc.recorded_requests();
                let checked_out_base = calls.iter().any(|c| {
                    c.program == "git"
                        && c.args == vec!["checkout", "origin/main", "--", path]
                });
                let verified_diff = calls.iter().any(|c| {
                    c.program == "git"
                        && c.args == vec!["diff", "--quiet", "origin/main", "--", path]
                });
                ensure(
                    checked_out_base && verified_diff,
                    format!("expected PreserveManual checkout + Reconcile diff verification, got {calls:?}"),
                )
            },
        )
        .then(
            "the orchestration completes with exit code zero by invoking the generator command",
            |w, _| {
                let rep = w.orchestrate_report.as_ref().ok_or("report missing")?;
                ensure(
                    rep.status == MergeOrchestrateStatus::Completed && rep.exit_code() == 0,
                    format!("expected Completed (exit 0), got {:?}", rep.status),
                )?;
                let calls = w.repo_proc.recorded_requests();
                ensure(
                    calls
                        .iter()
                        .any(|c| c.program == "forge-repo" && c.args == vec!["ui", "build"]),
                    format!("expected generator command `forge-repo ui build`, got {calls:?}"),
                )
            },
        )
        .then(
            "the regenerated asset is staged without any manual hand merge",
            |w, _| {
                let path = w.target_path.as_deref().ok_or("target path missing")?;
                let calls = w.repo_proc.recorded_requests();
                ensure(
                    calls
                        .iter()
                        .any(|c| c.program == "git" && c.args == vec!["add", "--", path]),
                    "regenerated asset must be staged via `git add`",
                )?;
                ensure(
                    w.repo_fs.call_count() == 0,
                    "generated conflict must never be hand-edited via RepoFs",
                )
            },
        )
        .then(
            "the orchestration exits with needs decision status and exit code three",
            |w, _| {
                let rep = w.orchestrate_report.as_ref().ok_or("report missing")?;
                ensure(
                    rep.status == MergeOrchestrateStatus::NeedsDecision && rep.exit_code() == 3,
                    format!("expected NeedsDecision (exit 3), got {:?}", rep.status),
                )
            },
        )
        .then(
            "the decision payload names the semantic conflict with zero mutating commands executed",
            |w, _| {
                let rep = w.orchestrate_report.as_ref().ok_or("report missing")?;
                let path = w.target_path.as_deref().ok_or("target path missing")?;
                let decision = rep.decision.as_ref().ok_or("missing DecisionPayload")?;
                ensure(
                    decision.conflicts.iter().any(|c| c.path == path),
                    format!("DecisionPayload must name `{path}`"),
                )?;
                ensure(
                    rep.executed_steps.is_empty(),
                    "zero plan steps may execute on SharedSemantic escalation",
                )?;
                let calls = w.repo_proc.recorded_requests();
                let mutating = calls.iter().any(|c| {
                    matches!(
                        c.args.first().map(String::as_str),
                        Some("rebase" | "checkout" | "add" | "commit" | "update-ref" | "worktree")
                    )
                });
                ensure(
                    !mutating && w.repo_fs.call_count() == 0,
                    format!("zero mutating commands may run past semantic stop point: {calls:?}"),
                )
            },
        );

    verify(FEATURE, &steps).expect("saga_merge_pin_gen2.feature passed");
}
