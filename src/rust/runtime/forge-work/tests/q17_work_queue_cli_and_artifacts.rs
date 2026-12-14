#![cfg(all(feature = "worker", feature = "publication"))]
//! Q17 Slice 2 behavioral tests for `forge_work::work_queue`,
//! `forge_work::worker::cli_parser`, and `forge_work::publication::cicd_artifacts`.

use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_work::drive_packet::DrivePacketSettled;
use forge_work::kernel::VisibilityBoundary;
use forge_work::publication::cicd_artifacts::{
    extract_stage_evidence_from_receipt, parse_test_summary, StageEvidenceParams,
};
use forge_work::work_queue::boot::memory::register_store as register_memory_store;
use forge_work::work_queue::{
    empty_metadata, normalize_touched_files, register_service,
    register_service_with_clock, required_stage_facts_for_advance, touched_files_intersect,
    validate_terminal_closure, AdvanceStageInput, BacklogEnqueueInput, BlockKind, ClaimWorkInput,
    ClaimWorkspaceOrderBindingInput, ExplicitDependencySpec, IntakeKind, MemoryWorkQueueStore,
    OpenBlockDecisionInput, PacketSettleIntakeInput, PacketSliceSpec, RecordStageFactInput,
    ResolveBlockDecisionInput, StageFact, TerminalOutcome, TerminalSettleInput, WorkItemKind,
    WorkQueueConfig, WorkQueueError, WorkQueueRequest, WorkQueueResponse, WorkQueueService,
    WorkState, DRIVE_PACKET_SETTLE_KIND, MAX_BASE_RANK, MAX_TOUCHED_FILES,
    WORK_BACKLOG_ENQUEUE_KIND,
};
use forge_work::worker::cli_parser::{classify_provider_error, CliParser};
use forge_work::worker::types::StopProof;
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use uuid::Uuid;

fn test_projects() -> BTreeSet<String> {
    BTreeSet::from(["homelab".to_string()])
}

fn test_service(
    clock_ms: i64,
) -> (
    MemoryWorkQueueStore,
    WorkQueueService<MemoryWorkQueueStore>,
    Arc<AtomicI64>,
) {
    let store = MemoryWorkQueueStore::new("mission-control", VisibilityBoundary::Internal);
    let clock = Arc::new(AtomicI64::new(clock_ms));
    let c = Arc::clone(&clock);
    let service = WorkQueueService::with_clock(
        "mission-control",
        test_projects(),
        store.clone(),
        Arc::new(move || c.load(Ordering::SeqCst)),
    )
    .unwrap();
    (store, service, clock)
}

fn enroll_worker(store: &MemoryWorkQueueStore, principal: &str, capability: &str) {
    store.enroll_principal(
        principal,
        "mission-control",
        VisibilityBoundary::Internal,
        true,
    );
    store.grant_capability(
        principal,
        "mission-control",
        "homelab",
        capability,
        VisibilityBoundary::Internal,
        None,
    );
}

fn enqueue_spec(
    title: &str,
    base_rank: i32,
    capability: &str,
    touched_files: &[&str],
) -> BacklogEnqueueInput {
    BacklogEnqueueInput {
        work_item_id: None,
        project_alias: "homelab".into(),
        visibility_boundary: VisibilityBoundary::Internal,
        correlation_id: None,
        parent_work_item_id: None,
        work_key: None,
        work_kind: WorkItemKind::Feature,
        title: title.into(),
        base_rank,
        required_capability: capability.into(),
        touched_files: touched_files.iter().map(|s| (*s).to_string()).collect(),
        explicit_dependencies: Vec::new(),
        policy_digest: None,
        idempotency_key: None,
        metadata: empty_metadata(),
        now_unix_ms: 0,
    }
}

struct WrongResponseStore;
impl IoClient for WrongResponseStore {
    type Request = WorkQueueRequest;
    type Response = WorkQueueResponse;
    type Error = WorkQueueError;

    fn execute(&self, request: WorkQueueRequest) -> Result<WorkQueueResponse, WorkQueueError> {
        match request {
            WorkQueueRequest::CurrentClaimSeq { .. } => Ok(WorkQueueResponse::WorkItem(None)),
            _ => Ok(WorkQueueResponse::ClaimSeq(0)),
        }
    }
}

fn valid_tree(ch: &str) -> String {
    ch.repeat(40)
}

fn stopped_proof() -> StopProof {
    StopProof {
        unit_name: "forge-coding-unit.scope".into(),
        scope_stopped: true,
        source: "fixture".into(),
        checked_at: "2026-12-14T00:00:00Z".into(),
    }
}

#[test]
fn work_queue_types_enum_parsing_display_and_validators_enforce_all_bounds() {
    for (raw, expected) in [
        ("completed", TerminalOutcome::Completed),
        ("cancelled", TerminalOutcome::Cancelled),
    ] {
        assert_eq!(TerminalOutcome::parse(raw).unwrap(), expected);
        assert_eq!(expected.as_str(), raw);
    }
    assert!(TerminalOutcome::parse("failed").is_err());

    for fact in StageFact::ALL {
        assert_eq!(StageFact::parse(fact.as_str()).unwrap(), fact);
    }
    assert!(StageFact::parse("unknown_fact").is_err());

    for (raw, expected) in [
        ("unmet_dependency", BlockKind::UnmetDependency),
        ("stage_failure", BlockKind::StageFailure),
        ("authorization_gate", BlockKind::AuthorizationGate),
    ] {
        assert_eq!(BlockKind::parse(raw).unwrap(), expected);
        assert_eq!(expected.as_str(), raw);
    }
    assert!(BlockKind::parse("hold").is_err());

    for (raw, expected) in [
        (WORK_BACKLOG_ENQUEUE_KIND, IntakeKind::WorkBacklogEnqueue),
        (DRIVE_PACKET_SETTLE_KIND, IntakeKind::DrivePacketSettle),
    ] {
        assert_eq!(IntakeKind::parse(raw).unwrap(), expected);
        assert_eq!(expected.as_str(), raw);
    }
    assert!(IntakeKind::parse("other@1").is_err());

    for (raw, expected) in [
        ("feature", WorkItemKind::Feature),
        ("defect", WorkItemKind::Defect),
        ("chore", WorkItemKind::Chore),
        ("spike", WorkItemKind::Spike),
        ("release", WorkItemKind::Release),
        ("incident", WorkItemKind::Incident),
    ] {
        assert_eq!(WorkItemKind::parse(raw).unwrap(), expected);
        assert_eq!(expected.as_str(), raw);
    }
    assert!(WorkItemKind::parse("epic").is_err());

    let uid = Uuid::new_v4();
    let did = Uuid::new_v4();
    for err in [
        WorkQueueError::Validation("v".into()),
        WorkQueueError::Unauthorized("u".into()),
        WorkQueueError::NotFound("n".into()),
        WorkQueueError::Conflict("c".into()),
        WorkQueueError::ClaimSelection {
            correlation_id: uid,
            matches: 2,
        },
        WorkQueueError::MissingStageFact {
            work_item_id: uid,
            target_state: WorkState::Stage2Main,
            missing_fact: StageFact::Merged,
        },
        WorkQueueError::Blocked {
            work_item_id: uid,
            decision_id: did,
            block_kind: BlockKind::AuthorizationGate,
            rule_id: "gate.deploy".into(),
        },
        WorkQueueError::InvalidTransition {
            work_item_id: uid,
            from: WorkState::Queued,
            to: WorkState::Stage4Qa,
            reason: "skip".into(),
        },
        WorkQueueError::Store("s".into()),
    ] {
        assert!(!err.to_string().is_empty());
    }

    assert_eq!(
        required_stage_facts_for_advance(uid, WorkState::Stage4Qa, WorkState::Done).unwrap(),
        &[StageFact::Deployed, StageFact::QaPassed]
    );
    assert!(required_stage_facts_for_advance(uid, WorkState::Queued, WorkState::Done).is_err());

    assert!(
        validate_terminal_closure(WorkState::InProgress, Some(TerminalOutcome::Completed), None)
            .is_err()
    );
    assert!(validate_terminal_closure(WorkState::Done, None, None).is_err());
    assert!(
        validate_terminal_closure(WorkState::Queued, Some(TerminalOutcome::Cancelled), Some(1))
            .is_err()
    );

    assert!(!touched_files_intersect(&[], &["a.rs".into()]));
    assert!(!touched_files_intersect(&["a.rs".into()], &[]));
    let many: Vec<String> = (0..=MAX_TOUCHED_FILES).map(|i| format!("f{i}.rs")).collect();
    assert!(normalize_touched_files(&many).is_err());
    for bad in [
        "",
        "/abs/path.rs",
        "dir/",
        "a\\b.rs",
        "a//b.rs",
        "a/\x01.rs",
        "a/./b.rs",
        "a/../b.rs",
    ] {
        assert!(normalize_touched_files(&[bad.into()]).is_err(), "{bad}");
    }
    assert_eq!(
        normalize_touched_files(&["./src/a.rs".into(), "src/a.rs".into()]).unwrap(),
        vec!["src/a.rs".to_string()]
    );

    assert!(WorkQueueConfig::new("   ", test_projects()).validate().is_err());
    assert!(WorkQueueConfig::new("owner", BTreeSet::from(["bad project".to_string()]))
        .validate()
        .is_err());

    let mut bad_cap = enqueue_spec("ok", 10, "A", &[]);
    assert!(bad_cap.clone().normalize_and_validate().is_err());
    bad_cap.required_capability = "Upper.cap".into();
    assert!(bad_cap.normalize_and_validate().is_err());

    let mut bad_meta = enqueue_spec("ok", 10, "coding.task.execute", &[]);
    bad_meta.base_rank = MAX_BASE_RANK + 1;
    assert!(bad_meta.clone().normalize_and_validate().is_err());
    bad_meta.base_rank = 10;
    bad_meta.title = "   ".into();
    assert!(bad_meta.clone().normalize_and_validate().is_err());
    bad_meta.title = "ok".into();
    bad_meta.work_key = Some("bad key".into());
    assert!(bad_meta.clone().normalize_and_validate().is_err());
    bad_meta.work_key = None;
    bad_meta.idempotency_key = Some("bad key".into());
    assert!(bad_meta.clone().normalize_and_validate().is_err());
    bad_meta.idempotency_key = None;
    bad_meta.metadata = json!(["not-obj"]);
    assert!(bad_meta.clone().normalize_and_validate().is_err());
    bad_meta.metadata = json!({"big": "x".repeat(40_000)});
    assert!(bad_meta.normalize_and_validate().is_err());

    assert!(ClaimWorkInput {
        project_alias: "homelab".into(),
        principal_id: "bad principal".into(),
        lease_token: Uuid::new_v4(),
        lease_ttl_secs: 60,
        now_unix_ms: 1,
        workspace_binding: None,
    }
    .validate()
    .is_err());

    let mut enq = enqueue_spec("ok", 10, "coding.task.execute", &[]);
    enq.work_item_id = Some(Uuid::nil());
    assert!(enq.clone().normalize_and_validate().is_err());
    enq.work_item_id = None;
    enq.work_key = Some("valid.key".into());
    enq.idempotency_key = Some("valid:idem".into());
    assert!(enq.normalize_and_validate().is_ok());

    let mut slice = PacketSliceSpec {
        work_item_id: Some(Uuid::nil()),
        work_key: Some("k".into()),
        work_kind: WorkItemKind::Feature,
        title: "t".into(),
        base_rank: 1,
        required_capability: "coding.task.execute".into(),
        touched_files: vec![],
        explicit_dependencies: vec![],
        idempotency_key: Some("i".into()),
        metadata: empty_metadata(),
    };
    assert!(slice.clone().normalize_and_validate().is_err());
    slice.work_item_id = None;
    assert!(slice.normalize_and_validate().is_ok());

    assert!(PacketSettleIntakeInput {
        project_alias: "homelab".into(),
        visibility_boundary: VisibilityBoundary::Internal,
        correlation_id: None,
        policy_digest: None,
        slices: vec![],
        now_unix_ms: 1,
    }
    .normalize_and_validate()
    .is_err());

    let res = ClaimWorkspaceOrderBindingInput::reserve(Uuid::new_v4(), Uuid::new_v4());
    assert!(res.validate().is_ok());
    for bad_bind in [
        ClaimWorkspaceOrderBindingInput {
            claim_id: None,
            workspace_order_lease: Uuid::new_v4(),
            correlation_id: None,
            writer_job_uid: None,
        },
        ClaimWorkspaceOrderBindingInput {
            claim_id: Some(Uuid::nil()),
            workspace_order_lease: Uuid::new_v4(),
            correlation_id: None,
            writer_job_uid: Some(Uuid::new_v4()),
        },
        ClaimWorkspaceOrderBindingInput {
            claim_id: None,
            workspace_order_lease: Uuid::nil(),
            correlation_id: None,
            writer_job_uid: Some(Uuid::new_v4()),
        },
    ] {
        assert!(bad_bind.validate().is_err());
    }

    assert!(ClaimWorkInput {
        project_alias: "homelab".into(),
        principal_id: "worker:1".into(),
        lease_token: Uuid::nil(),
        lease_ttl_secs: 60,
        now_unix_ms: 1,
        workspace_binding: None,
    }
    .validate()
    .is_err());
    assert!(ClaimWorkInput {
        project_alias: "homelab".into(),
        principal_id: "worker:1".into(),
        lease_token: Uuid::new_v4(),
        lease_ttl_secs: 1,
        now_unix_ms: 1,
        workspace_binding: None,
    }
    .validate()
    .is_err());

    assert!(RecordStageFactInput {
        project_alias: "homelab".into(),
        visibility_boundary: VisibilityBoundary::Internal,
        candidate_tree_sha: valid_tree("a"),
        candidate_commit_oid: Some("bad-oid".into()),
        work_item_id: None,
        stage_fact: StageFact::Merged,
        actor_id: "guardian".into(),
        evidence_ref: "ev://1".into(),
        artifact_sha256: None,
        correlation_id: None,
        metadata: empty_metadata(),
        now_unix_ms: 1,
    }
    .validate()
    .is_err());

    for bad_adv in [
        AdvanceStageInput {
            work_item_id: Uuid::nil(),
            expected_version: 1,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 1,
        },
        AdvanceStageInput {
            work_item_id: uid,
            expected_version: 0,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 1,
        },
        AdvanceStageInput {
            work_item_id: uid,
            expected_version: 1,
            target_state: WorkState::Queued,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 1,
        },
    ] {
        assert!(bad_adv.validate().is_err());
    }

    assert!(TerminalSettleInput {
        work_item_id: Uuid::nil(),
        expected_version: 1,
        outcome: TerminalOutcome::Cancelled,
        now_unix_ms: 1,
    }
    .validate()
    .is_err());
    assert!(TerminalSettleInput {
        work_item_id: uid,
        expected_version: 0,
        outcome: TerminalOutcome::Cancelled,
        now_unix_ms: 1,
    }
    .validate()
    .is_err());

    assert!(OpenBlockDecisionInput {
        decision_id: None,
        work_item_id: Uuid::nil(),
        correlation_id: None,
        transition: "a->b".into(),
        to_state: None,
        block_kind: BlockKind::StageFailure,
        rule_id: "r1".into(),
        policy_version: "v1".into(),
        evidence_ref: None,
        resolution: None,
        metadata: empty_metadata(),
        now_unix_ms: 1,
    }
    .validate()
    .is_err());
    assert!(OpenBlockDecisionInput {
        decision_id: None,
        work_item_id: uid,
        correlation_id: None,
        transition: "a->b".into(),
        to_state: None,
        block_kind: BlockKind::StageFailure,
        rule_id: "bad rule!".into(),
        policy_version: "v1".into(),
        evidence_ref: Some(" ".into()),
        resolution: Some(" ".into()),
        metadata: empty_metadata(),
        now_unix_ms: 1,
    }
    .validate()
    .is_err());

    assert!(ResolveBlockDecisionInput {
        decision_id: Uuid::nil(),
        resolved_by: "op".into(),
        resolution: None,
        now_unix_ms: 1,
    }
    .validate()
    .is_err());
    assert!(ResolveBlockDecisionInput {
        decision_id: did,
        resolved_by: "op".into(),
        resolution: Some("   ".into()),
        now_unix_ms: 1,
    }
    .validate()
    .is_err());
}

#[test]
fn work_queue_service_boot_wrong_responses_and_advance_workspace_claim() {
    let bad_cfg = WorkQueueConfig::new("owner", BTreeSet::new());
    let boot_err = register_service(bad_cfg).err().unwrap();
    assert!(boot_err.to_string().contains("allowed_projects"));

    let good_cfg = WorkQueueConfig::new("mission-control", test_projects());
    let clk = Arc::new(AtomicI64::new(10_000));
    let clk_c = clk.clone();
    let frozen = Registry::new()
        .register(register_memory_store("mission-control", VisibilityBoundary::Internal).unwrap())
        .unwrap()
        .register(
            register_service_with_clock(
                good_cfg.clone(),
                Some(Arc::new(move || clk_c.load(Ordering::SeqCst))),
            )
            .unwrap(),
        )
        .unwrap()
        .freeze()
        .unwrap();
    let (((), store_factory), service_factory) = frozen.into_factories();
    assert_eq!(service_factory.config(), &good_cfg);
    let mem = store_factory.create().unwrap();
    let built_svc = service_factory.build(mem.clone()).unwrap();
    assert_eq!(built_svc.allowed_projects(), &test_projects());
    let _ = built_svc.store();

    assert!(WorkQueueService::with_clock(
        "mission-control",
        BTreeSet::new(),
        mem,
        Arc::new(|| 1),
    )
    .is_err());

    let wrong = WorkQueueService::with_clock(
        "mission-control",
        test_projects(),
        WrongResponseStore,
        Arc::new(|| 5_000),
    )
    .unwrap();
    assert!(matches!(
        wrong.enqueue_backlog(enqueue_spec("a", 1, "coding.task.execute", &[])),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.intake_settled_packet(PacketSettleIntakeInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            correlation_id: None,
            policy_digest: None,
            slices: vec![PacketSliceSpec {
                work_item_id: None,
                work_key: None,
                work_kind: WorkItemKind::Feature,
                title: "s".into(),
                base_rank: 1,
                required_capability: "coding.task.execute".into(),
                touched_files: vec![],
                explicit_dependencies: vec![],
                idempotency_key: None,
                metadata: empty_metadata(),
            }],
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.claim_next("homelab", "worker:a", Uuid::new_v4(), None),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.record_stage_fact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: valid_tree("a"),
            candidate_commit_oid: None,
            work_item_id: None,
            stage_fact: StageFact::Merged,
            actor_id: "g".into(),
            evidence_ref: "ev://1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.advance_stage(AdvanceStageInput {
            work_item_id: Uuid::new_v4(),
            expected_version: 1,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(valid_tree("a")),
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.settle_terminal(Uuid::new_v4(), 1, TerminalOutcome::Cancelled),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.open_authorization_gate(Uuid::new_v4(), "a->b", None, "r", "v1", None, None),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: Uuid::new_v4(),
            correlation_id: None,
            transition: "a->b".into(),
            to_state: None,
            block_kind: BlockKind::StageFailure,
            rule_id: "r".into(),
            policy_version: "v1".into(),
            evidence_ref: None,
            resolution: None,
            metadata: empty_metadata(),
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.resolve_block_decision(Uuid::new_v4(), "op", None),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.get_work_item(Uuid::new_v4()),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.list_dependencies(Uuid::new_v4()),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.list_open_blocks(Uuid::new_v4()),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.current_claim_seq("homelab"),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.get_claim_workspace_binding(Uuid::new_v4()),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.find_claim_binding_by_workspace_order(Uuid::new_v4()),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.find_claim_binding_by_writer_job_uid(Uuid::new_v4()),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.list_claim_workspace_bindings(Uuid::new_v4()),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.read_dora_metrics("homelab"),
        Err(WorkQueueError::Store(_))
    ));
    assert!(matches!(
        wrong.read_toc_telemetry("homelab", true),
        Err(WorkQueueError::Store(_))
    ));

    let failed_settled = DrivePacketSettled {
        request_id: "req-fail".into(),
        correlation_id: Uuid::new_v4(),
        sub_event_id: Uuid::new_v4(),
        project_alias: "homelab".into(),
        final_stage: "drive.plan_ingested".into(),
        status: "failed",
        sequence: 1,
        result_revision: None,
        receipt_sha256: "a".repeat(64),
        main_updated: false,
        workspace_wake_enqueued: false,
        replayed: false,
    };
    assert!(built_svc
        .intake_from_drive_packet_settled(&failed_settled, VisibilityBoundary::Internal, None, vec![])
        .is_err());

    let (store, service, _clock) = test_service(100_000);
    enroll_worker(&store, "worker:agy", "coding.task.execute");
    assert!(matches!(
        service.advance_workspace_claim(Uuid::new_v4(), valid_tree("1"), valid_tree("2")),
        Err(WorkQueueError::NotFound(_))
    ));

    let order_lease = Uuid::new_v4();
    let spec = enqueue_spec("Workspace claim slice", 10, "coding.task.execute", &["a.rs"]);
    service.enqueue_backlog(spec).unwrap();
    let claimed = service
        .claim_next_with_workspace_binding(
            "homelab",
            "worker:agy",
            Uuid::new_v4(),
            Some(600),
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: order_lease,
                correlation_id: None,
                writer_job_uid: Some(Uuid::new_v4()),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(claimed.item.work_state, WorkState::InProgress);
    let advanced = service
        .advance_workspace_claim(order_lease, valid_tree("1"), valid_tree("2"))
        .unwrap();
    assert_eq!(advanced.work_state, WorkState::Stage1Verify);
    let replayed = service
        .advance_workspace_claim(order_lease, valid_tree("1"), valid_tree("2"))
        .unwrap();
    assert_eq!(replayed.work_item_id, advanced.work_item_id);
    assert!(matches!(
        service.advance_workspace_claim(order_lease, valid_tree("3"), valid_tree("2")),
        Err(WorkQueueError::Conflict(_))
    ));
}

#[test]
fn memory_work_queue_store_covers_boundaries_conflicts_claims_stages_and_blocks() {
    let ext_store = MemoryWorkQueueStore::new("mission-control", VisibilityBoundary::External);
    assert!(matches!(
        ext_store.execute(WorkQueueRequest::EnqueueBacklog(enqueue_spec(
            "internal",
            10,
            "coding.task.execute",
            &[]
        ))),
        Err(WorkQueueError::Unauthorized(_))
    ));
    assert!(matches!(
        ext_store.execute(WorkQueueRequest::RecordStageFact(RecordStageFactInput {
            project_alias: "homelab".into(),
            visibility_boundary: VisibilityBoundary::Internal,
            candidate_tree_sha: valid_tree("a"),
            candidate_commit_oid: None,
            work_item_id: None,
            stage_fact: StageFact::Merged,
            actor_id: "g".into(),
            evidence_ref: "ev://1".into(),
            artifact_sha256: None,
            correlation_id: None,
            metadata: empty_metadata(),
            now_unix_ms: 1,
        })),
        Err(WorkQueueError::Unauthorized(_))
    ));

    let (store, service, clock) = test_service(10_000);
    enroll_worker(&store, "worker:1", "coding.task.execute");

    let fixed_id = Uuid::new_v4();
    let mut s1 = enqueue_spec("First", 5, "coding.task.execute", &["src/x.rs"]);
    s1.work_item_id = Some(fixed_id);
    s1.work_key = Some("k1".into());
    s1.idempotency_key = Some("idem-1".into());
    let e1 = service.enqueue_backlog(s1.clone()).unwrap();
    assert!(!e1.replayed);
    let e1_replay = service.enqueue_backlog(s1).unwrap();
    assert!(e1_replay.replayed);
    assert_eq!(e1_replay.item.work_item_id, fixed_id);

    let mut dup_id = enqueue_spec("Dup id", 5, "coding.task.execute", &[]);
    dup_id.work_item_id = Some(fixed_id);
    assert!(matches!(
        service.enqueue_backlog(dup_id),
        Err(WorkQueueError::Conflict(_))
    ));

    let mut bad_dep = enqueue_spec("Bad dep", 5, "coding.task.execute", &[]);
    bad_dep.explicit_dependencies.push(ExplicitDependencySpec {
        depends_on_work_item_id: Uuid::new_v4(),
        required_stage_fact: StageFact::Merged,
    });
    assert!(matches!(
        service.enqueue_backlog(bad_dep),
        Err(WorkQueueError::NotFound(_))
    ));

    let corr_missing = Uuid::new_v4();
    assert!(matches!(
        service.claim_next_with_workspace_binding(
            "homelab",
            "worker:1",
            Uuid::new_v4(),
            Some(60),
            ClaimWorkspaceOrderBindingInput::reserve(corr_missing, Uuid::new_v4()),
        ),
        Err(WorkQueueError::ClaimSelection { matches: 0, .. })
    ));

    let corr_dup = Uuid::new_v4();
    for title in ["dup-a", "dup-b"] {
        let mut s = enqueue_spec(title, 5, "coding.task.execute", &[]);
        s.correlation_id = Some(corr_dup);
        service.enqueue_backlog(s).unwrap();
    }
    assert!(matches!(
        service.claim_next_with_workspace_binding(
            "homelab",
            "worker:1",
            Uuid::new_v4(),
            Some(60),
            ClaimWorkspaceOrderBindingInput::reserve(corr_dup, Uuid::new_v4()),
        ),
        Err(WorkQueueError::ClaimSelection { matches: 2, .. })
    ));

    let job_uid = Uuid::new_v4();
    let order_a = Uuid::new_v4();
    let order_b = Uuid::new_v4();
    let c1 = service
        .claim_next_with_workspace_binding(
            "homelab",
            "worker:1",
            Uuid::new_v4(),
            Some(60),
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: order_a,
                correlation_id: None,
                writer_job_uid: Some(job_uid),
            },
        )
        .unwrap()
        .unwrap();
    assert!(service
        .find_claim_binding_by_writer_job_uid(job_uid)
        .unwrap()
        .is_some());
    assert!(matches!(
        service.claim_next_with_workspace_binding(
            "homelab",
            "worker:1",
            Uuid::new_v4(),
            Some(60),
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: order_a,
                correlation_id: None,
                writer_job_uid: Some(Uuid::new_v4()),
            },
        ),
        Err(WorkQueueError::Conflict(_))
    ));
    assert!(matches!(
        service.claim_next_with_workspace_binding(
            "homelab",
            "worker:1",
            Uuid::new_v4(),
            Some(60),
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: order_b,
                correlation_id: None,
                writer_job_uid: Some(job_uid),
            },
        ),
        Err(WorkQueueError::Conflict(_))
    ));

    assert!(matches!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: Uuid::new_v4(),
            expected_version: 1,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(valid_tree("a")),
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::NotFound(_))
    ));
    assert!(matches!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: c1.item.work_item_id,
            expected_version: 999,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(valid_tree("a")),
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Conflict(_))
    ));
    assert!(matches!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: c1.item.work_item_id,
            expected_version: c1.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Validation(_))
    ));

    let blk = service
        .open_authorization_gate(
            c1.item.work_item_id,
            "in_progress->stage1_verify",
            Some(WorkState::Stage1Verify),
            "gate.review",
            "v1",
            Some("ev://blk".into()),
            Some("need signoff".into()),
        )
        .unwrap();
    assert!(matches!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: c1.item.work_item_id,
            expected_version: c1.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(valid_tree("a")),
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Blocked { .. })
    ));
    assert!(matches!(
        service.resolve_block_decision(Uuid::new_v4(), "op", None),
        Err(WorkQueueError::NotFound(_))
    ));
    service
        .resolve_block_decision(blk.decision_id, "op", Some("approved".into()))
        .unwrap();
    assert!(matches!(
        service.resolve_block_decision(blk.decision_id, "op", None),
        Err(WorkQueueError::Conflict(_))
    ));

    let tree = valid_tree("a");
    let st1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: c1.item.work_item_id,
            expected_version: c1.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree),
            candidate_commit_oid: Some(valid_tree("b")),
            now_unix_ms: 0,
        })
        .unwrap();
    assert!(matches!(
        service.settle_terminal(st1.work_item_id, st1.version, TerminalOutcome::Completed),
        Err(WorkQueueError::InvalidTransition { .. })
    ));
    assert!(matches!(
        service.settle_terminal(Uuid::new_v4(), 1, TerminalOutcome::Cancelled),
        Err(WorkQueueError::NotFound(_))
    ));
    assert!(matches!(
        service.settle_terminal(st1.work_item_id, 999, TerminalOutcome::Cancelled),
        Err(WorkQueueError::Conflict(_))
    ));
    clock.store(20_000, Ordering::SeqCst);
    let done = service
        .settle_terminal(st1.work_item_id, st1.version, TerminalOutcome::Cancelled)
        .unwrap();
    assert_eq!(done.work_state, WorkState::Done);
    assert!(matches!(
        service.settle_terminal(done.work_item_id, done.version, TerminalOutcome::Cancelled),
        Err(WorkQueueError::InvalidTransition { .. })
    ));
    assert!(matches!(
        service.open_authorization_gate(done.work_item_id, "done->x", None, "r", "v1", None, None),
        Err(WorkQueueError::InvalidTransition { .. })
    ));
    assert!(matches!(
        service.open_authorization_gate(Uuid::new_v4(), "x->y", None, "r", "v1", None, None),
        Err(WorkQueueError::NotFound(_))
    ));
}

#[test]
fn cli_parser_covers_antigravity_codex_grok_muse_stderr_priority_and_bounds() {
    let conv = "11111111-1111-4111-8111-111111111111";
    let other_conv = "22222222-2222-4222-8222-222222222222";

    assert!(CliParser::new("unknown-backend", None).is_err());

    // Antigravity: init, step_update (matching + mismatched), denied_actions, failure error object, duplicate result
    let mut agy = CliParser::new("antigravity", Some(conv)).unwrap();
    agy.feed(
        format!("{{\"event\":\"step_update\",\"step_update\":{{\"conversation_id\":\"{conv}\"}}}}\n")
            .as_bytes(),
        false,
    )
    .unwrap();
    assert!(agy
        .feed(
            format!(
                "{{\"event\":\"step_update\",\"step_update\":{{\"conversation_id\":\"{other_conv}\"}}}}\n"
            )
            .as_bytes(),
            false,
        )
        .is_err());
    // Trailing record without newline flushed by finish()
    agy.feed(
        format!(
            "{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"{conv}\",\"status\":\"ERROR\",\"error\":{{\"code\":\"RATE_LIMIT\",\"message\":\"permission denied by policy\"}},\"denied_actions\":[\"bash\"],\"response\":\"\"}}}}"
        )
        .as_bytes(),
        false,
    )
    .unwrap();
    assert!(!agy.complete);
    let out = agy.finish(1, stopped_proof(), false).unwrap();
    assert_eq!(out.status, "blocked_permission");
    assert!(agy.has_blocked_diagnostic());

    // Antigravity duplicate terminal result & missing conversation_id
    let mut agy_dup = CliParser::new("antigravity", None).unwrap();
    assert!(agy_dup
        .feed(b"{\"event\":\"result\",\"result\":{\"status\":\"SUCCESS\",\"response\":\"ok\"}}\n", false)
        .is_err());
    let mut agy2 = CliParser::new("antigravity", None).unwrap();
    let res_line = format!(
        "{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"{conv}\",\"status\":\"SUCCESS\",\"response\":\"done\"}}}}\n"
    );
    agy2.feed(res_line.as_bytes(), false).unwrap();
    assert!(agy2.feed(res_line.as_bytes(), false).is_err());

    // Codex: declined command_execution, turn.failed (object & string), failure priority escalation, duplicate turn.completed
    let mut cdx = CliParser::new("codex", None).unwrap();
    cdx.feed(
        format!("{{\"type\":\"thread.started\",\"thread_id\":\"{conv}\"}}\n").as_bytes(),
        false,
    )
    .unwrap();
    cdx.feed(
        b"{\"type\":\"item.completed\",\"item\":{\"type\":\"command_execution\",\"status\":\"declined\"}}\n",
        false,
    )
    .unwrap();
    cdx.feed(
        b"{\"type\":\"turn.failed\",\"error\":{\"message\":\"generic failure\",\"code\":\"E1\"}}\n",
        false,
    )
    .unwrap();
    cdx.feed(
        b"{\"type\":\"turn.failed\",\"error\":\"invalid_api_key authentication failed\"}\n",
        false,
    )
    .unwrap();
    cdx.feed(
        b"{\"type\":\"error\",\"message\":\"insufficient_quota usage limit reached\",\"code\":\"quota\"}\n",
        false,
    )
    .unwrap();
    assert_eq!(cdx.failure.as_deref(), Some("quota_blocked"));
    let quota_out = cdx.finish(1, stopped_proof(), false).unwrap();
    assert_eq!(quota_out.status, "quota_blocked");

    // Codex invalid item text & duplicate turn.completed
    let mut cdx_err = CliParser::new("codex", None).unwrap();
    assert!(cdx_err
        .feed(b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":123}}\n", false)
        .is_err());
    cdx_err.feed(b"{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1}}\n", false).unwrap();
    assert!(cdx_err.feed(b"{\"type\":\"turn.completed\"}\n", false).is_err());

    // Stderr trimming (>4096 bytes) + stderr_denied ("no output produced") -> blocked_permission
    let mut cdx_stderr = CliParser::new("codex", Some(conv)).unwrap();
    let big_stderr = format!("{}permission that headless mode cannot prompt", "x".repeat(5000));
    cdx_stderr.feed(big_stderr.as_bytes(), true).unwrap();
    assert_eq!(cdx_stderr.stderr_tail.len(), 4096);
    let denied_out = cdx_stderr.finish(0, stopped_proof(), false).unwrap();
    assert_eq!(denied_out.status, "blocked_permission");

    // Grok: text + end with permission_cancelled, end with cancelled, and malformed event error
    let mut grok_perm = CliParser::new("grok", Some(conv)).unwrap();
    let grok_perm_evt = json!({
        "type": "end",
        "sessionId": conv,
        "requestId": "req-1",
        "cwd": "/run/forge-coding-workspace",
        "stopReason": "cancelled",
        "cancellationCategory": "permission_cancelled",
    });
    grok_perm
        .feed(format!("{grok_perm_evt}\n").as_bytes(), false)
        .unwrap();
    assert!(grok_perm.grok_cancelled());
    assert!(grok_perm.grok_permission_cancelled());
    assert_eq!(
        grok_perm.finish(1, stopped_proof(), false).unwrap().status,
        "blocked_permission"
    );

    let mut grok_cancel = CliParser::new("grok", Some(conv)).unwrap();
    let grok_cancel_evt = json!({
        "type": "error",
        "message": "cancelled",
        "stopReason": "cancelled",
    });
    grok_cancel
        .feed(format!("{grok_cancel_evt}\n").as_bytes(), false)
        .unwrap();
    assert_eq!(
        grok_cancel.finish(1, stopped_proof(), false).unwrap().status,
        "cancelled"
    );
    let mut grok_bad = CliParser::new("grok", None).unwrap();
    assert!(grok_bad.feed(b"{\"type\":\"text\",\"data\":123}\n", false).is_err());

    // Muse: cancelled + malformed event error
    let mut muse_cancel = CliParser::new("muse", Some(conv)).unwrap();
    let run_id = "33333333-3333-4333-8333-333333333333";
    let muse_evt = json!({
        "schema_version": 1,
        "payload_schema_version": 1,
        "sequence": 1,
        "causation_id": run_id,
        "stream": {"kind": "session", "id": conv},
        "payload_type": "run.terminal.cancelled",
        "payload": {
            "kind": "run_terminal",
            "terminal": "cancelled",
            "reason": "stop",
            "command_id": run_id,
            "run_stream": {"kind": "run", "id": run_id},
        },
    });
    muse_cancel
        .feed(format!("{muse_evt}\n").as_bytes(), false)
        .unwrap();
    assert!(muse_cancel.muse_cancelled());
    assert_eq!(
        muse_cancel.finish(1, stopped_proof(), false).unwrap().status,
        "cancelled"
    );
    let mut muse_bad = CliParser::new("muse", None).unwrap();
    assert!(muse_bad.feed(b"{\"schema_version\":99}\n", false).is_err());

    // Empty response / incomplete returns failed; oversized response exceeds max_result_bytes
    let mut agy_empty = CliParser::new("antigravity", Some(conv)).unwrap();
    agy_empty
        .feed(
            format!(
                "{{\"event\":\"result\",\"result\":{{\"conversation_id\":\"{conv}\",\"status\":\"SUCCESS\",\"response\":\"   \"}}}}\n"
            )
            .as_bytes(),
            false,
        )
        .unwrap();
    assert_eq!(agy_empty.finish(0, stopped_proof(), false).unwrap().status, "failed");

    let mut grok_big = CliParser::new("grok", Some(conv)).unwrap();
    let chunk = format!("{{\"type\":\"text\",\"data\":\"{}\"}}\n", "a".repeat(2_000_000));
    for _ in 0..9 {
        grok_big.feed(chunk.as_bytes(), false).unwrap();
    }
    let end_evt = json!({
        "type": "end",
        "sessionId": conv,
        "requestId": "req-big",
        "cwd": "/run/forge-coding-workspace",
        "stopReason": "end_turn",
    });
    grok_big.feed(format!("{end_evt}\n").as_bytes(), false).unwrap();
    let big_out = grok_big.finish(0, stopped_proof(), false).unwrap();
    assert_eq!(big_out.status, "failed");
    assert!(big_out.summary.contains("resource bound"));

    // classify_provider_error entry point
    assert!(!classify_provider_error("rate limit exceeded").is_empty());
}

#[test]
fn cicd_artifacts_parser_covers_unittest_node_test_cargo_and_receipt_extraction() {
    // Python unittest OK with skipped
    let py_ok = "test_a ... ok\nRan 12 tests in 0.42s\n\nOK (skipped=2)\n";
    let (p, f, s, doc) = parse_test_summary(py_ok, "unittest", "test", None);
    assert_eq!((p, f, s), (Some(10), Some(0), Some(2)));
    assert_eq!(doc["framework"], "unittest");

    // Python unittest FAILED with failures, errors, skipped, FAIL:/ERROR: headers
    let py_fail = concat!(
        "FAIL: test_alpha (suite.TestA)\n",
        "ERROR: test_beta (suite.TestB)\n",
        "Ran 5 test in 0.10s\n",
        "FAILED (failures=1, errors=1, skipped=1)\n"
    );
    let (p, f, s, doc) = parse_test_summary(py_fail, "unittest", "test", None);
    assert_eq!((p, f, s), (Some(2), Some(2), Some(1)));
    assert_eq!(doc["cases"].as_array().unwrap().len(), 2);

    // Node test reporter tallies
    let node_log = "# tests 9\n# pass 6\n# fail 2\n# skipped 1\n";
    let (p, f, s, doc) = parse_test_summary(node_log, "node", "test", None);
    assert_eq!((p, f, s), (Some(6), Some(2), Some(1)));
    assert_eq!(doc["framework"], "node-test");

    // Cargo test summaries + FAILED test names
    let cargo_log = concat!(
        "test alpha::one ... ok\n",
        "test beta::two ... FAILED\n",
        "test result: FAILED. 4 passed; 1 failed; 2 ignored; 0 measured; 0 filtered out;\n"
    );
    let (p, f, s, doc) = parse_test_summary(cargo_log, "cargo", "test", None);
    assert_eq!((p, f, s), (Some(4), Some(1), Some(2)));
    assert_eq!(doc["cases"][0]["name"], "beta::two");

    // Non-test / unrecognized output returns empty summary
    let (p, f, s, doc) = parse_test_summary("plain build log", "build", "build", None);
    assert_eq!((p, f, s), (None, None, None));
    assert_eq!(doc, json!({}));

    // extract_stage_evidence_from_receipt with FORGE_FIXED_CHECK_END markers and log slicing
    let log_bytes = concat!(
        "FORGE_FIXED_CHECK_START 0\n",
        "test unit_a ... ok\n",
        "test result: ok. 3 passed; 0 failed; 0 ignored;\n",
        "FORGE_FIXED_CHECK_END 0 rc=0 elapsed_ms=120\n",
        "FORGE_FIXED_CHECK_START 1\n",
        "Ran 4 tests in 0.05s\n",
        "FAILED (failures=1)\n",
        "FAIL: test_broken\n",
        "FORGE_FIXED_CHECK_END 1 rc=1 elapsed_ms=95\n"
    )
    .as_bytes();
    let receipt = json!({
        "checks": [
            {"index": 0, "argv": ["/usr/bin/make", "ci"], "returncode": 0},
            {"index": 1, "argv": ["/usr/bin/python3", "-m", "unittest"], "returncode": 1},
        ]
    });
    let params = StageEvidenceParams {
        project_alias: "homelab".into(),
        action_id: "10000000-0000-4000-8000-000000000001".into(),
        correlation_id: "22222222-2222-4222-8222-222222222222".into(),
        job_name: "forge-native-candidate".into(),
        commit_sha: "a".repeat(40),
        branch_scope: "detached".into(),
        pipeline_scope: "branch".into(),
        receipt_sha256: "b".repeat(64),
        task_id: Some("55555555-5555-4555-8555-555555555555".into()),
        build_number: Some(42),
        branch_name: Some("feature/agy".into()),
    };
    let stages = extract_stage_evidence_from_receipt(&receipt, Some(log_bytes), &params);
    assert_eq!(stages.len(), 2);
    assert_eq!(stages[0].0["status"], "passed");
    assert_eq!(stages[1].0["status"], "failed");
    assert!(!stages[1].1.is_empty());
}
