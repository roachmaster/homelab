use super::*;
use crate::boot::memory::MemoryRepoFs;

fn sample_request(role: TakeoverActorRole, route: TakeoverRoute) -> TakeoverRequest {
    TakeoverRequest {
        version: 1,
        workflow_id: "11111111-1111-4111-8111-111111111111".into(),
        actor_id: match role {
            TakeoverActorRole::Owner => "lrocha".into(),
            TakeoverActorRole::Coordinator => "codex".into(),
            TakeoverActorRole::ExternalAgent => "muse".into(),
        },
        actor_role: role,
        recorded_at: "2026-11-30T21:20:00Z".into(),
        trigger: TakeoverTrigger::StoppedAtCheckpointWithVerifiedWork,
        route,
        checkpoint_ref: "/mnt/data/homelab-build/cleanup-conflicts-20261121/checkpoint.json".into(),
        verified_commit: "a".repeat(40),
        verified_tree: "b".repeat(40),
        release_record_ref: Some("release-record.json".into()),
        superseded_task_ids: vec!["22222222-2222-4222-8222-222222222222".into()],
        reason: "Verified fix ready while delivery stopped at approval checkpoint".into(),
    }
}

#[test]
fn owner_takeover_records_actor_state_and_blocks_resume_or_double_apply() {
    let fs = MemoryRepoFs::new();
    fs.seed(
        "/repo/cp.json",
        serde_json::to_vec(&json!({"version": 1, "release_id": "rel-1"})).unwrap(),
    );

    let rec = record_takeover_in_checkpoint(
        &fs,
        Path::new("/repo"),
        Path::new("cp.json"),
        &sample_request(TakeoverActorRole::Owner, TakeoverRoute::Takeover),
    )
    .unwrap();
    assert_eq!(rec.actor_id, "lrocha");
    assert_eq!(
        rec.workflow_state_after,
        WorkflowStateAfter::TakenOverClosed
    );
    assert!(rec.automation_frozen);
    assert_eq!(rec.record_sha256.len(), 64);

    // Second attempt (either Resume by Coordinator or another Takeover by Owner) fails closed.
    let resume_err = record_takeover_in_checkpoint(
        &fs,
        Path::new("/repo"),
        Path::new("cp.json"),
        &sample_request(TakeoverActorRole::Coordinator, TakeoverRoute::Resume),
    )
    .unwrap_err();
    assert!(resume_err
        .to_string()
        .contains("cannot resume or double-apply"));

    let double_err = record_takeover_in_checkpoint(
        &fs,
        Path::new("/repo"),
        Path::new("cp.json"),
        &sample_request(TakeoverActorRole::Owner, TakeoverRoute::Takeover),
    )
    .unwrap_err();
    assert!(double_err
        .to_string()
        .contains("cannot resume or double-apply"));
}

#[test]
fn external_agent_and_coordinator_takeover_roles_fail_closed() {
    let ext_takeover = validate_and_build_takeover(
        &sample_request(TakeoverActorRole::ExternalAgent, TakeoverRoute::Takeover),
        None,
    );
    assert!(ext_takeover.is_err());

    let ext_resume = validate_and_build_takeover(
        &sample_request(TakeoverActorRole::ExternalAgent, TakeoverRoute::Resume),
        None,
    );
    assert!(ext_resume.is_err());

    let coord_takeover = validate_and_build_takeover(
        &sample_request(TakeoverActorRole::Coordinator, TakeoverRoute::Takeover),
        None,
    );
    assert!(coord_takeover.is_err());

    // Coordinator may resume when no prior owner takeover closed the workflow.
    let coord_resume = validate_and_build_takeover(
        &sample_request(TakeoverActorRole::Coordinator, TakeoverRoute::Resume),
        None,
    )
    .unwrap();
    assert_eq!(
        coord_resume.workflow_state_after,
        WorkflowStateAfter::ResumedPending
    );
    assert!(!coord_resume.automation_frozen);
}

#[test]
fn muse_wait_keeps_heartbeat_skips_dependent_work_and_reports_once() {
    let first = evaluate_muse_wait_action(MuseWaitInput {
        automation_stopped: true,
        stall_already_reported: false,
        candidate_depends_on_stopped_work: true,
    });
    assert_eq!(
        first,
        MuseWaitAction {
            keep_heartbeat: true,
            claim_work: false,
            emit_stall_report: true,
        }
    );

    let repeat = evaluate_muse_wait_action(MuseWaitInput {
        automation_stopped: true,
        stall_already_reported: true,
        candidate_depends_on_stopped_work: true,
    });
    assert_eq!(
        repeat,
        MuseWaitAction {
            keep_heartbeat: true,
            claim_work: false,
            emit_stall_report: false,
        }
    );

    let independent = evaluate_muse_wait_action(MuseWaitInput {
        automation_stopped: true,
        stall_already_reported: true,
        candidate_depends_on_stopped_work: false,
    });
    assert!(independent.keep_heartbeat);
    assert!(independent.claim_work);
    assert!(!independent.emit_stall_report);
}
