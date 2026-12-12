//! Step bindings for features/forge_repo_release_takeover.feature.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_repo_tools::boot::memory::{MemoryRepoFs, MemoryRepoProcess};
use forge_repo_tools::{
    evaluate_muse_wait_action, record_takeover_in_checkpoint, register_repo_tools_with,
    run_release_procedure, validate_and_build_takeover, DeliveryCheckpoint, DeployChecklistInput,
    MuseWaitAction, MuseWaitInput, ReleaseMode, ReleaseProcedureReport, RepoFsRequest,
    RepoFsResponse, TakeoverActorRole, TakeoverRecord, TakeoverRequest, TakeoverRoute,
    TakeoverTrigger, WorkflowStateAfter,
};
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::json;
use std::path::PathBuf;

const FEATURE: &str = include_str!("../features/forge_repo_release_takeover.feature");

#[derive(Default)]
struct World {
    release_report: Option<ReleaseProcedureReport>,
    saved_report: Option<ReleaseProcedureReport>,
    proc_calls: usize,
    validation_err: Option<String>,
    takeover_record: Option<TakeoverRecord>,
    resume_after_err: Option<String>,
    external_takeover_err: Option<String>,
    muse_first: Option<MuseWaitAction>,
    muse_repeat: Option<MuseWaitAction>,
}

fn valid_checkpoint(http_status: u16, grace_seconds: u64) -> DeliveryCheckpoint {
    DeliveryCheckpoint {
        version: 1,
        release_id: "release-bdd-1".into(),
        actor: "lrocha".into(),
        recorded_at: "2026-11-30T21:22:00Z".into(),
        source_branch: "forge/cleanup-bdd".into(),
        target_branch: "main".into(),
        candidate_commit: "a".repeat(40),
        expected_main: "b".repeat(40),
        cleanup_branches: vec!["forge/cleanup-bdd".into()],
        deploy: DeployChecklistInput {
            generated_config_path: "src/resources/deploy/mission-control/portal.env".into(),
            verify_config_path_exists: true,
            expected_unauth_http_status: http_status,
            restart_services: vec![
                "forge-ide-api.service".into(),
                "forge-ide-web.service".into(),
            ],
            entry_bridge_dependency: Some("forge-entry-bridge.service".into()),
            startup_grace_seconds: grace_seconds,
        },
        portal_api_unit: "forge-ide-api.service".into(),
        portal_web_unit: "forge-ide-web.service".into(),
        probe_url: "https://portal.thedevex.com/forge/v1/dispatch".into(),
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "a release checkpoint can pass all deployment contract checks",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "a release checkpoint needs valid HTTP status and startup grace values",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "a workflow checkpoint can record an owner takeover event",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "an external agent needs authorization rules while waiting on a stopped workflow",
            |_: &mut World, _| Ok(()),
        )
        .when("release rehearsal executes in dry-run mode", |w, _| {
            let fs = MemoryRepoFs::new();
            let proc = MemoryRepoProcess::default();
            fs.seed(
                "/repo/checkpoint.json",
                serde_json::to_vec(&valid_checkpoint(401, 15)).unwrap(),
            );
            fs.seed(
                "/repo/src/resources/deploy/mission-control/portal.env",
                b"BIND=127.0.0.1",
            );
            let reg = Registry::new()
                .register(
                    register_repo_tools_with(
                        forge_repo_tools::RepoToolsConfig {
                            repo_root: PathBuf::from("/repo"),
                            rust_root: PathBuf::from("/repo/src/rust"),
                        },
                        fs.clone(),
                        proc.clone(),
                    )
                    .map_err(|e| e.to_string())?,
                )
                .map_err(|e| format!("{:?}", e.reason()))?
                .freeze()
                .map_err(|e| format!("{e:?}"))?;
            let ((), factories) = reg.into_factories();
            let svc = factories.service.create().map_err(|e| e.to_string())?;
            let report = svc
                .run_release_procedure(
                    &PathBuf::from("checkpoint.json"),
                    Some(&PathBuf::from("release-record.json")),
                    ReleaseMode::DryRun,
                )
                .map_err(|e| e.to_string())?;
            let bytes = match fs
                .execute(RepoFsRequest::ReadBytes(PathBuf::from(
                    "/repo/release-record.json",
                )))
                .map_err(|e| e.to_string())?
            {
                RepoFsResponse::Bytes(b) => b,
                _ => return Err("unexpected ReadBytes response".into()),
            };
            w.saved_report = Some(
                serde_json::from_slice(&bytes).map_err(|e| format!("decode saved report: {e}"))?,
            );
            w.release_report = Some(report);
            w.proc_calls = proc.call_count();
            Ok(())
        })
        .when(
            "release validation checks a payload expecting HTTP 403 or zero grace",
            |w, _| {
                let fs = MemoryRepoFs::new();
                let proc = MemoryRepoProcess::default();
                fs.seed(
                    "/repo/bad-cp.json",
                    serde_json::to_vec(&valid_checkpoint(403, 0)).unwrap(),
                );
                fs.seed(
                    "/repo/src/resources/deploy/mission-control/portal.env",
                    b"BIND=127.0.0.1",
                );
                w.validation_err = run_release_procedure(
                    &fs,
                    &proc,
                    &PathBuf::from("/repo"),
                    &PathBuf::from("bad-cp.json"),
                    None,
                    ReleaseMode::Execute,
                )
                .err()
                .map(|e| e.to_string());
                w.proc_calls = proc.call_count();
                Ok(())
            },
        )
        .when(
            "the owner applies a takeover record and an automation resume runs afterward",
            |w, _| {
                let fs = MemoryRepoFs::new();
                fs.seed(
                    "/repo/cp.json",
                    serde_json::to_vec(&json!({"version": 1, "release_id": "rel-bdd"})).unwrap(),
                );
                let owner_req = TakeoverRequest {
                    version: 1,
                    workflow_id: "11111111-1111-4111-8111-111111111111".into(),
                    actor_id: "lrocha".into(),
                    actor_role: TakeoverActorRole::Owner,
                    recorded_at: "2026-11-30T21:22:00Z".into(),
                    trigger: TakeoverTrigger::StoppedAtCheckpointWithVerifiedWork,
                    route: TakeoverRoute::Takeover,
                    checkpoint_ref: "cp.json".into(),
                    verified_commit: "a".repeat(40),
                    verified_tree: "b".repeat(40),
                    release_record_ref: Some("release-record.json".into()),
                    superseded_task_ids: vec!["22222222-2222-4222-8222-222222222222".into()],
                    reason: "Verified candidate released manually".into(),
                };
                w.takeover_record = Some(
                    record_takeover_in_checkpoint(
                        &fs,
                        &PathBuf::from("/repo"),
                        &PathBuf::from("cp.json"),
                        &owner_req,
                    )
                    .map_err(|e| e.to_string())?,
                );
                let resume_req = TakeoverRequest {
                    actor_id: "codex".into(),
                    actor_role: TakeoverActorRole::Coordinator,
                    route: TakeoverRoute::Resume,
                    ..owner_req
                };
                w.resume_after_err = record_takeover_in_checkpoint(
                    &fs,
                    &PathBuf::from("/repo"),
                    &PathBuf::from("cp.json"),
                    &resume_req,
                )
                .err()
                .map(|e| e.to_string());
                Ok(())
            },
        )
        .when(
            "an external agent submits a takeover and Muse evaluates consecutive wait ticks",
            |w, _| {
                let ext_req = TakeoverRequest {
                    version: 1,
                    workflow_id: "11111111-1111-4111-8111-111111111111".into(),
                    actor_id: "muse".into(),
                    actor_role: TakeoverActorRole::ExternalAgent,
                    recorded_at: "2026-11-30T21:22:00Z".into(),
                    trigger: TakeoverTrigger::StoppedAtCheckpointWithVerifiedWork,
                    route: TakeoverRoute::Takeover,
                    checkpoint_ref: "cp.json".into(),
                    verified_commit: "a".repeat(40),
                    verified_tree: "b".repeat(40),
                    release_record_ref: None,
                    superseded_task_ids: Vec::new(),
                    reason: "Attempt external takeover".into(),
                };
                w.external_takeover_err = validate_and_build_takeover(&ext_req, None)
                    .err()
                    .map(|e| e.to_string());
                w.muse_first = Some(evaluate_muse_wait_action(MuseWaitInput {
                    automation_stopped: true,
                    stall_already_reported: false,
                    candidate_depends_on_stopped_work: true,
                }));
                w.muse_repeat = Some(evaluate_muse_wait_action(MuseWaitInput {
                    automation_stopped: true,
                    stall_already_reported: true,
                    candidate_depends_on_stopped_work: true,
                }));
                Ok(())
            },
        )
        .then(
            "zero subprocesses run and the durable report lists all three restarts",
            |w, _| {
                ensure(
                    w.proc_calls == 0,
                    format!("expected 0 subprocesses in dry-run, saw {}", w.proc_calls),
                )?;
                let report = w.release_report.as_ref().ok_or("missing release report")?;
                let saved = w.saved_report.as_ref().ok_or("missing saved report")?;
                ensure(
                    report == saved,
                    "durable release report does not match returned report",
                )?;
                ensure(
                    report.restarts_recorded.len() == 3,
                    format!("expected 3 restarts, got {:?}", report.restarts_recorded),
                )
            },
        )
        .then(
            "validation fails closed with zero subprocesses spawned",
            |w, _| {
                ensure(
                    w.validation_err.is_some(),
                    "expected invalid HTTP 403 / 0s grace payload to fail",
                )?;
                ensure(
                    w.proc_calls == 0,
                    format!("expected 0 subprocess calls, saw {}", w.proc_calls),
                )
            },
        )
        .then(
            "the owner takeover succeeds and any later resume attempt is refused",
            |w, _| {
                let rec = w
                    .takeover_record
                    .as_ref()
                    .ok_or("missing takeover record")?;
                ensure(
                    rec.workflow_state_after == WorkflowStateAfter::TakenOverClosed
                        && rec.automation_frozen,
                    "owner takeover did not freeze workflow as closed",
                )?;
                let err = w
                    .resume_after_err
                    .as_ref()
                    .ok_or("resume after owner takeover unexpectedly succeeded")?;
                ensure(
                    err.contains("cannot resume or double-apply"),
                    format!("unexpected error: {err}"),
                )
            },
        )
        .then(
            "external takeover fails and Muse emits only a single stall notice",
            |w, _| {
                let ext = w
                    .external_takeover_err
                    .as_ref()
                    .ok_or("external takeover unexpectedly succeeded")?;
                ensure(
                    ext.contains("external agent cannot"),
                    format!("unexpected error: {ext}"),
                )?;
                let first = w.muse_first.ok_or("missing first Muse wait action")?;
                let repeat = w.muse_repeat.ok_or("missing repeated Muse wait action")?;
                ensure(
                    first.keep_heartbeat && !first.claim_work && first.emit_stall_report,
                    format!("unexpected first wait action: {first:?}"),
                )?;
                ensure(
                    repeat.keep_heartbeat && !repeat.claim_work && !repeat.emit_stall_report,
                    format!("unexpected repeat wait action: {repeat:?}"),
                )
            },
        )
}

#[test]
fn forge_repo_release_takeover_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_repo_release_takeover.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 4);
}
