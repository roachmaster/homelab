//! Unit & component tests for the mechanical `WorkState` queue (`forge_work::work_queue`).

use super::*;
use crate::drive_packet::DrivePacketSettled;
use crate::kernel::VisibilityBoundary;
use forge_core::bootstrap::{Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Barrier};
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

#[test]
fn locked_work_state_enum_rejects_superseded_and_gate_states() {
    assert_eq!(
        WorkState::ALL.map(WorkState::as_str),
        [
            "queued",
            "in_progress",
            "stage1_verify",
            "stage2_main",
            "stage3_rc",
            "stage4_qa",
            "done",
        ]
    );
    for forbidden in [
        "backlog",
        "ready",
        "waiting_authorization",
        "authorization_gate",
        "blocked",
        "merged",
    ] {
        assert!(
            WorkState::parse(forbidden).is_err(),
            "superseded or gate state `{forbidden}` must not parse as WorkState"
        );
    }
}

#[test]
fn aging_arithmetic_drops_rank_exactly_every_three_claim_rounds() {
    // Base rank 10 enqueued at claim_seq = 0:
    // rounds 0, 1, 2 -> rank 10; rounds 3, 4, 5 -> rank 9; round 6 -> rank 8; round 9 -> rank 7.
    let expected = [
        (0, 10),
        (1, 10),
        (2, 10),
        (3, 9),
        (4, 9),
        (5, 9),
        (6, 8),
        (8, 8),
        (9, 7),
    ];
    for (current_seq, want_rank) in expected {
        assert_eq!(
            compute_dynamic_rank(10, 0, current_seq),
            want_rank,
            "current_seq={current_seq} should produce dynamic_rank={want_rank}"
        );
    }

    // Future enqueued_at_claim_seq is clamped via GREATEST(0, current - enqueued).
    assert_eq!(compute_dynamic_rank(10, 12, 5), 10);

    // End-to-end queue aging boundary proof:
    // Item A enqueued at claim_seq = 0 with base_rank = 10.
    // Two filler items claim rounds 0->1 and 1->2 (passed_rounds = 2): Item A still has rank 10,
    // so fresh Item B (base_rank = 9, enqueued at seq = 2) beats Item A and claims round 2->3.
    // Now current_claim_seq = 3 (passed_rounds for A = 3 => dynamic_rank = 10 - 1 = 9).
    // Fresh Item C (base_rank = 9, enqueued at seq = 3 => dynamic_rank = 9, later enqueued_at_claim_seq)
    // loses the tie-break to aged Item A!
    let (store, service, clock) = test_service(1_797_000_000_000);
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");

    let item_a = service
        .enqueue_backlog(enqueue_spec("Aged item A", 10, "coding.task.execute", &[]))
        .unwrap()
        .item;
    assert_eq!(item_a.enqueued_at_claim_seq, 0);

    // Two urgent items advance claim_seq from 0 -> 1 -> 2.
    let urgent_1 = service
        .enqueue_backlog(enqueue_spec("Urgent 1", 1, "coding.task.execute", &[]))
        .unwrap()
        .item;
    let urgent_2 = service
        .enqueue_backlog(enqueue_spec("Urgent 2", 2, "coding.task.execute", &[]))
        .unwrap()
        .item;

    let c1 = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .unwrap();
    assert_eq!(c1.item.work_item_id, urgent_1.work_item_id);
    assert_eq!((c1.claim_seq_before, c1.claim_seq_after), (0, 1));

    let c2 = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .unwrap();
    assert_eq!(c2.item.work_item_id, urgent_2.work_item_id);
    assert_eq!((c2.claim_seq_before, c2.claim_seq_after), (1, 2));

    // At claim_seq = 2 (passed_rounds for A = 2 < 3): A still has dynamic_rank = 10.
    // Enqueue B with base_rank = 9 -> B wins round 2->3.
    clock.fetch_add(1_000, Ordering::SeqCst);
    let item_b = service
        .enqueue_backlog(enqueue_spec("Fresh item B", 9, "coding.task.execute", &[]))
        .unwrap()
        .item;
    assert_eq!(item_b.enqueued_at_claim_seq, 2);

    let c3 = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .unwrap();
    assert_eq!(c3.item.work_item_id, item_b.work_item_id);
    assert_eq!(c3.dynamic_rank, 9);
    assert_eq!(c3.claim_seq_after, 3);

    // At claim_seq = 3 (passed_rounds for A = 3): A's dynamic_rank drops to 9!
    // Enqueue C with base_rank = 10 (enqueued at 3 -> dynamic_rank = 10) and D with base_rank = 9
    // (enqueued at 3 -> dynamic_rank = 9, loses enqueued_at_claim_seq tie-break to A).
    clock.fetch_add(1_000, Ordering::SeqCst);
    let _item_c = service
        .enqueue_backlog(enqueue_spec("Fresh item C", 10, "coding.task.execute", &[]))
        .unwrap();
    let _item_d = service
        .enqueue_backlog(enqueue_spec("Fresh item D", 9, "coding.task.execute", &[]))
        .unwrap();

    let c4 = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .unwrap();
    assert_eq!(c4.item.work_item_id, item_a.work_item_id);
    assert_eq!(c4.dynamic_rank, 9);
    assert_eq!(c4.item.work_state, WorkState::InProgress);
    assert_eq!(
        c4.item.claimed_by.as_deref(),
        Some("forge_coding_worker:agy")
    );
}

#[test]
fn skip_locked_claiming_under_contention_skips_locked_rows_and_never_double_claims() {
    let (store, service, _) = test_service(1_797_000_000_000);
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");
    enroll_worker(&store, "forge_coding_worker:codex", "coding.task.execute");
    enroll_worker(&store, "forge_coding_worker:grok", "coding.task.execute");
    enroll_worker(&store, "forge_coding_worker:muse", "coding.task.execute");

    // 1. Explicit row-lock skip: lock top-ranked item 1; claim skips to item 2.
    let item_1 = service
        .enqueue_backlog(enqueue_spec("Top 1", 1, "coding.task.execute", &[]))
        .unwrap()
        .item;
    let item_2 = service
        .enqueue_backlog(enqueue_spec("Second 2", 2, "coding.task.execute", &[]))
        .unwrap()
        .item;

    store.hold_row_lock(item_1.work_item_id);
    let claimed_under_lock = service
        .claim_next("homelab", "forge_coding_worker:codex", Uuid::new_v4(), None)
        .unwrap()
        .expect("SKIP LOCKED must skip locked item_1 and claim item_2");
    assert_eq!(claimed_under_lock.item.work_item_id, item_2.work_item_id);
    assert_eq!(
        claimed_under_lock.item.claimed_by.as_deref(),
        Some("forge_coding_worker:codex")
    );

    // Releasing the lock lets the next worker claim item_1.
    store.release_row_lock(item_1.work_item_id);
    let claimed_after_release = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .unwrap();
    assert_eq!(claimed_after_release.item.work_item_id, item_1.work_item_id);

    // 2. Concurrent multi-thread contention across 4 agent-agnostic workers over 24 items.
    let mut enqueued_ids = HashSet::new();
    for i in 0..24 {
        let item = service
            .enqueue_backlog(enqueue_spec(
                &format!("Concurrent item {i}"),
                10 + i,
                "coding.task.execute",
                &[],
            ))
            .unwrap()
            .item;
        enqueued_ids.insert(item.work_item_id);
    }

    let workers = [
        "forge_coding_worker:agy",
        "forge_coding_worker:codex",
        "forge_coding_worker:grok",
        "forge_coding_worker:muse",
    ];
    let barrier = Arc::new(Barrier::new(workers.len()));
    let claimed_all: Vec<Uuid> = std::thread::scope(|s| {
        let mut handles = Vec::new();
        for worker in workers {
            let svc = service.clone();
            let bar = Arc::clone(&barrier);
            handles.push(s.spawn(move || {
                bar.wait();
                let mut mine = Vec::new();
                while let Some(claimed) = svc
                    .claim_next("homelab", worker, Uuid::new_v4(), None)
                    .unwrap()
                {
                    assert_eq!(claimed.item.work_state, WorkState::InProgress);
                    assert_eq!(claimed.item.claimed_by.as_deref(), Some(worker));
                    assert!(claimed.item.lease_token.is_some());
                    assert!(claimed.item.lease_expires_at_ms.is_some());
                    mine.push(claimed.item.work_item_id);
                }
                mine
            }));
        }
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });

    assert_eq!(claimed_all.len(), 24, "every item claimed exactly once");
    let unique: HashSet<Uuid> = claimed_all.into_iter().collect();
    assert_eq!(unique, enqueued_ids, "no double-claims or missed items");
    assert_eq!(service.current_claim_seq("homelab").unwrap(), 26);
}

#[test]
fn capability_mismatch_inactive_revoked_and_expired_grants_never_claim() {
    let now = 1_797_000_000_000;
    let (store, service, _) = test_service(now);

    // Enqueue a GPU task requiring `gpu.inference.execute`.
    let gpu_item = service
        .enqueue_backlog(enqueue_spec("GPU job", 1, "gpu.inference.execute", &[]))
        .unwrap()
        .item;

    // 1. Unenrolled principal cannot claim.
    assert!(service
        .claim_next("homelab", "unknown:worker", Uuid::new_v4(), None)
        .unwrap()
        .is_none());

    // 2. Enrolled worker with a DIFFERENT capability (`coding.task.execute`) never claims.
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");
    assert!(service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .is_none());

    // 3. Inactive principal with matching capability never claims.
    store.enroll_principal(
        "forge_gpu_worker:inactive",
        "mission-control",
        VisibilityBoundary::Internal,
        false,
    );
    store.grant_capability(
        "forge_gpu_worker:inactive",
        "mission-control",
        "homelab",
        "gpu.inference.execute",
        VisibilityBoundary::Internal,
        None,
    );
    assert!(service
        .claim_next("homelab", "forge_gpu_worker:inactive", Uuid::new_v4(), None)
        .unwrap()
        .is_none());

    // 4. Expired grant never claims.
    store.enroll_principal(
        "forge_gpu_worker:expired",
        "mission-control",
        VisibilityBoundary::Internal,
        true,
    );
    store.grant_capability(
        "forge_gpu_worker:expired",
        "mission-control",
        "homelab",
        "gpu.inference.execute",
        VisibilityBoundary::Internal,
        Some(now - 1),
    );
    assert!(service
        .claim_next("homelab", "forge_gpu_worker:expired", Uuid::new_v4(), None)
        .unwrap()
        .is_none());

    // 5. Revoked grant never claims.
    enroll_worker(&store, "forge_gpu_worker:revoked", "gpu.inference.execute");
    store.revoke_capability(
        "forge_gpu_worker:revoked",
        "mission-control",
        "homelab",
        "gpu.inference.execute",
    );
    assert!(service
        .claim_next("homelab", "forge_gpu_worker:revoked", Uuid::new_v4(), None)
        .unwrap()
        .is_none());

    // 6. Active principal with matching capability claims the item!
    enroll_worker(&store, "forge_gpu_worker", "gpu.inference.execute");
    let claimed = service
        .claim_next("homelab", "forge_gpu_worker", Uuid::new_v4(), None)
        .unwrap()
        .expect("matching capability principal must claim");
    assert_eq!(claimed.item.work_item_id, gpu_item.work_item_id);
}

#[test]
fn touched_files_intersection_inserts_merged_dependencies_and_non_intersect_inserts_none() {
    let (store, service, _) = test_service(1_797_000_000_000);
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");
    enroll_worker(&store, "forge_coding_worker:codex", "coding.task.execute");

    // Enqueue A via work.backlog.enqueue@1 touching [src/a.rs, src/shared.rs].
    let item_a = service
        .enqueue_backlog(enqueue_spec(
            "Slice A",
            10,
            "coding.task.execute",
            &["./src/shared.rs", "src/a.rs"],
        ))
        .unwrap();
    assert_eq!(
        item_a.item.intake_kind,
        Some(IntakeKind::WorkBacklogEnqueue)
    );
    assert_eq!(item_a.item.touched_files, vec!["src/a.rs", "src/shared.rs"]);
    assert!(item_a.auto_dependency_ids.is_empty());

    // Enqueue B touching [src/shared.rs, src/b.rs] -> intersects A -> edge (B -> A, 'merged').
    let item_b = service
        .enqueue_backlog(enqueue_spec(
            "Slice B",
            1, // even higher base_rank than A, must still wait for A's 'merged' fact!
            "coding.task.execute",
            &["src/shared.rs", "src/b.rs"],
        ))
        .unwrap();
    assert_eq!(item_b.auto_dependency_ids, vec![item_a.item.work_item_id]);
    let b_deps = service.list_dependencies(item_b.item.work_item_id).unwrap();
    assert_eq!(b_deps.len(), 1);
    assert_eq!(b_deps[0].depends_on_work_item_id, item_a.item.work_item_id);
    assert_eq!(b_deps[0].required_stage_fact, StageFact::Merged);

    // Enqueue C touching disjoint [src/c.rs] -> ZERO dependency edges.
    let item_c = service
        .enqueue_backlog(enqueue_spec(
            "Slice C",
            20,
            "coding.task.execute",
            &["src/c.rs"],
        ))
        .unwrap();
    assert!(item_c.auto_dependency_ids.is_empty());
    assert!(service
        .list_dependencies(item_c.item.work_item_id)
        .unwrap()
        .is_empty());

    // B cannot be claimed while A lacks 'merged'; worker 1 claims A, worker 2 claims C (skipping B).
    let claim_1 = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .unwrap();
    assert_eq!(claim_1.item.work_item_id, item_a.item.work_item_id);

    let claim_2 = service
        .claim_next("homelab", "forge_coding_worker:codex", Uuid::new_v4(), None)
        .unwrap()
        .unwrap();
    assert_eq!(claim_2.item.work_item_id, item_c.item.work_item_id);

    // Queue returns None while B is blocked on A's 'merged' fact.
    assert!(service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .is_none());

    // Advance A -> stage1_verify, record 'merged' stage_fact, advance A -> stage2_main.
    // B immediately unlocks even though A is NOT 'done' (still in stage2_main)!
    let tree_a = "a".repeat(40);
    let a_s1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: item_a.item.work_item_id,
            expected_version: claim_1.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree_a.clone()),
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    service
        .record_stage_fact_simple(
            "homelab",
            &tree_a,
            Some(a_s1.work_item_id),
            StageFact::Merged,
            "forge-ci",
            "evidence://stage1-merge",
        )
        .unwrap();
    let a_s2 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: a_s1.work_item_id,
            expected_version: a_s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    assert_eq!(a_s2.work_state, WorkState::Stage2Main);

    let claim_b = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .expect("B must unlock once A records stage_fact='merged' while A is in stage2_main");
    assert_eq!(claim_b.item.work_item_id, item_b.item.work_item_id);

    // drive.packet.settle@1 intake stamps current claim_seq (now 3) and auto-derives intra-packet
    // touched_files edges without linking to already-merged A!
    let settled = DrivePacketSettled {
        request_id: "req-1".into(),
        correlation_id: Uuid::new_v4(),
        sub_event_id: Uuid::new_v4(),
        project_alias: "homelab".into(),
        final_stage: "drive.plan_ingested".into(),
        status: "succeeded",
        sequence: 3,
        result_revision: None,
        receipt_sha256: "f".repeat(64),
        main_updated: false,
        workspace_wake_enqueued: false,
        replayed: false,
    };
    let packet_items = service
        .intake_from_drive_packet_settled(
            &settled,
            VisibilityBoundary::Internal,
            None,
            vec![
                PacketSliceSpec {
                    work_item_id: None,
                    work_key: Some("PKT-1".into()),
                    work_kind: WorkItemKind::Feature,
                    title: "Packet slice 1".into(),
                    base_rank: 50,
                    required_capability: "coding.task.execute".into(),
                    touched_files: vec!["src/packet_common.rs".into()],
                    explicit_dependencies: Vec::new(),
                    idempotency_key: Some("pkt-slice-1".into()),
                    metadata: empty_metadata(),
                },
                PacketSliceSpec {
                    work_item_id: None,
                    work_key: Some("PKT-2".into()),
                    work_kind: WorkItemKind::Feature,
                    title: "Packet slice 2".into(),
                    base_rank: 50,
                    required_capability: "coding.task.execute".into(),
                    touched_files: vec!["src/packet_common.rs".into(), "src/pkt2.rs".into()],
                    explicit_dependencies: Vec::new(),
                    idempotency_key: Some("pkt-slice-2".into()),
                    metadata: empty_metadata(),
                },
                PacketSliceSpec {
                    work_item_id: None,
                    work_key: Some("PKT-3".into()),
                    work_kind: WorkItemKind::Feature,
                    title: "Packet slice 3 (disjoint)".into(),
                    base_rank: 50,
                    required_capability: "coding.task.execute".into(),
                    touched_files: vec!["src/pkt3_only.rs".into()],
                    explicit_dependencies: Vec::new(),
                    idempotency_key: Some("pkt-slice-3".into()),
                    metadata: empty_metadata(),
                },
            ],
        )
        .unwrap();
    assert_eq!(packet_items.len(), 3);
    for enq in &packet_items {
        assert_eq!(enq.item.work_state, WorkState::Queued);
        assert_eq!(enq.item.intake_kind, Some(IntakeKind::DrivePacketSettle));
        assert_eq!(enq.item.enqueued_at_claim_seq, 3);
        assert_eq!(enq.item.correlation_id, Some(settled.correlation_id));
    }
    assert!(packet_items[0].auto_dependency_ids.is_empty());
    assert_eq!(
        packet_items[1].auto_dependency_ids,
        vec![packet_items[0].item.work_item_id]
    );
    assert!(packet_items[2].auto_dependency_ids.is_empty());
}

#[test]
fn stage_advancement_requires_stage_facts_and_terminal_writes_are_atomic_with_settled_at() {
    let (store, service, clock) = test_service(1_797_000_000_000);
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");

    let item = service
        .enqueue_backlog(enqueue_spec(
            "Full SDLC item",
            10,
            "coding.task.execute",
            &[],
        ))
        .unwrap()
        .item;
    let claimed = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .unwrap()
        .item;

    let tree = "1".repeat(40);
    // Stage 0 -> Stage 1 requires candidate_tree_sha.
    assert!(matches!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: claimed.work_item_id,
            expected_version: claimed.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Validation(_))
    ));

    let s1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: claimed.work_item_id,
            expected_version: claimed.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree.clone()),
            candidate_commit_oid: Some("2".repeat(40)),
            now_unix_ms: 0,
        })
        .unwrap();
    assert_eq!(s1.work_state, WorkState::Stage1Verify);
    assert!(s1.terminal_outcome.is_none());
    assert!(s1.settled_at_ms.is_none());

    // Advancing stage1_verify -> stage2_main WITHOUT 'merged' fact MUST fail!
    assert_eq!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: s1.work_item_id,
            expected_version: s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::MissingStageFact {
            work_item_id: s1.work_item_id,
            target_state: WorkState::Stage2Main,
            missing_fact: StageFact::Merged,
        })
    );

    // Record 'merged' -> advance to stage2_main.
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s1.work_item_id),
            StageFact::Merged,
            "forge-ci",
            "ev://merged",
        )
        .unwrap();
    let s2 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s1.work_item_id,
            expected_version: s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    assert_eq!(s2.work_state, WorkState::Stage2Main);

    // stage2_main -> stage3_rc requires 'main_embedded_passed'.
    assert_eq!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: s2.work_item_id,
            expected_version: s2.version,
            target_state: WorkState::Stage3Rc,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::MissingStageFact {
            work_item_id: s2.work_item_id,
            target_state: WorkState::Stage3Rc,
            missing_fact: StageFact::MainEmbeddedPassed,
        })
    );
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s2.work_item_id),
            StageFact::MainEmbeddedPassed,
            "forge_branch_guardian",
            "ev://stage2",
        )
        .unwrap();
    let s3 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s2.work_item_id,
            expected_version: s2.version,
            target_state: WorkState::Stage3Rc,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    assert_eq!(s3.work_state, WorkState::Stage3Rc);

    // stage3_rc -> stage4_qa requires 'rc_passed'.
    assert_eq!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: s3.work_item_id,
            expected_version: s3.version,
            target_state: WorkState::Stage4Qa,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::MissingStageFact {
            work_item_id: s3.work_item_id,
            target_state: WorkState::Stage4Qa,
            missing_fact: StageFact::RcPassed,
        })
    );
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s3.work_item_id),
            StageFact::RcPassed,
            "forge_branch_guardian",
            "ev://stage3",
        )
        .unwrap();
    let s4 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s3.work_item_id,
            expected_version: s3.version,
            target_state: WorkState::Stage4Qa,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    assert_eq!(s4.work_state, WorkState::Stage4Qa);

    // stage4_qa -> done requires BOTH 'deployed' and 'qa_passed'.
    assert_eq!(
        service.settle_terminal(s4.work_item_id, s4.version, TerminalOutcome::Completed),
        Err(WorkQueueError::MissingStageFact {
            work_item_id: s4.work_item_id,
            target_state: WorkState::Done,
            missing_fact: StageFact::Deployed,
        })
    );
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s4.work_item_id),
            StageFact::Deployed,
            "forge_release_publisher",
            "ev://deployed",
        )
        .unwrap();
    assert_eq!(
        service.settle_terminal(s4.work_item_id, s4.version, TerminalOutcome::Completed),
        Err(WorkQueueError::MissingStageFact {
            work_item_id: s4.work_item_id,
            target_state: WorkState::Done,
            missing_fact: StageFact::QaPassed,
        })
    );
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s4.work_item_id),
            StageFact::QaPassed,
            "forge-qa",
            "ev://qa-passed",
        )
        .unwrap();

    // Terminal completion atomically writes work_state='done', terminal_outcome='completed', settled_at.
    clock.fetch_add(5_000, Ordering::SeqCst);
    let done = service
        .settle_terminal(s4.work_item_id, s4.version, TerminalOutcome::Completed)
        .unwrap();
    assert_eq!(done.work_state, WorkState::Done);
    assert_eq!(done.terminal_outcome, Some(TerminalOutcome::Completed));
    assert_eq!(done.settled_at_ms, Some(clock.load(Ordering::SeqCst)));
    validate_terminal_closure(done.work_state, done.terminal_outcome, done.settled_at_ms).unwrap();

    // No further transitions allowed out of terminal done.
    assert!(matches!(
        service.settle_terminal(done.work_item_id, done.version, TerminalOutcome::Cancelled),
        Err(WorkQueueError::InvalidTransition { .. })
    ));

    // Cancellation from queued writes terminal_outcome='cancelled' + settled_at atomically.
    let cancel_target = service
        .enqueue_backlog(enqueue_spec("Cancel me", 50, "coding.task.execute", &[]))
        .unwrap()
        .item;
    let cancelled = service
        .settle_terminal(
            cancel_target.work_item_id,
            cancel_target.version,
            TerminalOutcome::Cancelled,
        )
        .unwrap();
    assert_eq!(cancelled.work_state, WorkState::Done);
    assert_eq!(cancelled.terminal_outcome, Some(TerminalOutcome::Cancelled));
    assert_eq!(cancelled.settled_at_ms, Some(clock.load(Ordering::SeqCst)));
    validate_terminal_closure(
        cancelled.work_state,
        cancelled.terminal_outcome,
        cancelled.settled_at_ms,
    )
    .unwrap();

    // Direct terminal-closure validator rejects every malformed pair (0090 biconditional).
    assert!(validate_terminal_closure(WorkState::Done, None, None).is_err());
    assert!(
        validate_terminal_closure(WorkState::Done, Some(TerminalOutcome::Completed), None).is_err()
    );
    assert!(validate_terminal_closure(WorkState::Done, None, Some(123)).is_err());
    assert!(validate_terminal_closure(
        WorkState::Stage4Qa,
        Some(TerminalOutcome::Completed),
        Some(123)
    )
    .is_err());
    assert_eq!(item.work_state, WorkState::Queued);
}

#[test]
fn authorization_gate_opens_decision_without_changing_work_state_and_preserves_pipeline_position() {
    let (store, service, clock) = test_service(1_797_000_000_000);
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");

    // 1. Authorization gate while queued keeps work_state='queued' and prevents claiming.
    let queued_item = service
        .enqueue_backlog(enqueue_spec("Gated queued", 1, "coding.task.execute", &[]))
        .unwrap()
        .item;
    let queued_gate = service
        .open_authorization_gate(
            queued_item.work_item_id,
            "queued->in_progress",
            Some(WorkState::InProgress),
            "gate.owner_approval",
            "v1",
            Some("ev://gate-q".into()),
            Some("awaiting owner approval".into()),
        )
        .unwrap();
    assert_eq!(queued_gate.block_kind, BlockKind::AuthorizationGate);
    assert!(queued_gate.resolved_at_ms.is_none());
    assert_eq!(queued_gate.from_state, Some(WorkState::Queued));

    // Item keeps its exact work_state = 'queued'.
    let reloaded = service
        .get_work_item(queued_item.work_item_id)
        .unwrap()
        .unwrap();
    assert_eq!(reloaded.work_state, WorkState::Queued);
    assert_eq!(reloaded.version, queued_item.version);

    // Claiming skips the authorization-blocked item.
    assert!(service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .is_none());

    // Resolving the gate lets the item be claimed without re-enqueuing.
    clock.fetch_add(1_000, Ordering::SeqCst);
    let resolved = service
        .resolve_block_decision(queued_gate.decision_id, "leonardo", Some("approved".into()))
        .unwrap();
    assert!(resolved.resolved_at_ms.is_some());
    assert_eq!(resolved.resolved_by.as_deref(), Some("leonardo"));
    assert!(service
        .list_open_blocks(queued_item.work_item_id)
        .unwrap()
        .is_empty());

    let claimed = service
        .claim_next("homelab", "forge_coding_worker:agy", Uuid::new_v4(), None)
        .unwrap()
        .expect("resolved authorization_gate must allow claim")
        .item;
    assert_eq!(claimed.work_item_id, queued_item.work_item_id);

    // 2. Authorization gate mid-pipeline (stage3_rc -> stage4_qa) preserves work_state='stage3_rc'.
    let tree = "3".repeat(40);
    let s1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: claimed.work_item_id,
            expected_version: claimed.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree.clone()),
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s1.work_item_id),
            StageFact::Merged,
            "ci",
            "ev://1",
        )
        .unwrap();
    let s2 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s1.work_item_id,
            expected_version: s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s2.work_item_id),
            StageFact::MainEmbeddedPassed,
            "guardian",
            "ev://2",
        )
        .unwrap();
    let s3 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s2.work_item_id,
            expected_version: s2.version,
            target_state: WorkState::Stage3Rc,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    service
        .record_stage_fact_simple(
            "homelab",
            &tree,
            Some(s3.work_item_id),
            StageFact::RcPassed,
            "guardian",
            "ev://3",
        )
        .unwrap();

    // Open authorization gate at stage3_rc.
    let prod_gate = service
        .open_authorization_gate(
            s3.work_item_id,
            "stage3_rc->stage4_qa",
            Some(WorkState::Stage4Qa),
            "gate.release_signoff",
            "v1",
            Some("ev://rc-receipt".into()),
            Some("awaiting Leonardo release signoff".into()),
        )
        .unwrap();
    assert_eq!(prod_gate.block_kind, BlockKind::AuthorizationGate);
    assert!(prod_gate.resolved_at_ms.is_none());

    // Pipeline position stays at stage3_rc.
    assert_eq!(
        service
            .get_work_item(s3.work_item_id)
            .unwrap()
            .unwrap()
            .work_state,
        WorkState::Stage3Rc
    );

    // Stage advancement is blocked while gate is open (still preserves stage3_rc).
    assert_eq!(
        service.advance_stage(AdvanceStageInput {
            work_item_id: s3.work_item_id,
            expected_version: s3.version,
            target_state: WorkState::Stage4Qa,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        }),
        Err(WorkQueueError::Blocked {
            work_item_id: s3.work_item_id,
            decision_id: prod_gate.decision_id,
            block_kind: BlockKind::AuthorizationGate,
            rule_id: "gate.release_signoff".into(),
        })
    );
    assert_eq!(
        service
            .get_work_item(s3.work_item_id)
            .unwrap()
            .unwrap()
            .work_state,
        WorkState::Stage3Rc
    );

    // Resolving the gate allows stage3_rc -> stage4_qa cleanly.
    clock.fetch_add(2_000, Ordering::SeqCst);
    service
        .resolve_block_decision(prod_gate.decision_id, "leonardo", Some("authorized".into()))
        .unwrap();
    let s4 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s3.work_item_id,
            expected_version: s3.version,
            target_state: WorkState::Stage4Qa,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    assert_eq!(s4.work_state, WorkState::Stage4Qa);
}

#[test]
fn prepared_group_registration_freezes_and_enforces_binding_requirements() {
    let bad = WorkQueueConfig::new("", test_projects());
    assert!(register_service(bad).is_err());

    let cfg = WorkQueueConfig::new("mission-control", test_projects());
    // Missing store binding must reject at freeze.
    let missing = Registry::new()
        .register(register_service(cfg.clone()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("service without store binding must fail freeze");
    assert_eq!(
        missing.reason(),
        &ValidationError::MissingRequirement {
            group: WORK_QUEUE_SERVICE_GROUP_ID.into(),
            binding: WORK_QUEUE_STORE_BINDING.into(),
        }
    );

    // Valid composition with in-memory store freezes cleanly and runs end-to-end.
    let frozen = Registry::new()
        .register(
            boot::memory::register_store("mission-control", VisibilityBoundary::Internal).unwrap(),
        )
        .unwrap()
        .register(register_service(cfg).unwrap())
        .unwrap()
        .freeze()
        .expect("registry with store + service must freeze");
    let (((), store_factory), service_factory) = frozen.into_factories();
    let store = store_factory.create().unwrap();
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");
    let service = service_factory.build(store).unwrap();
    let enq = service
        .enqueue_backlog(enqueue_spec(
            "Wired via PreparedGroup",
            10,
            "coding.task.execute",
            &[],
        ))
        .unwrap();
    assert_eq!(enq.item.work_state, WorkState::Queued);
}

#[test]
fn claim_workspace_binding_input_validates_non_nil_uuids_and_defaults_claim_id() {
    let lease_token = Uuid::new_v4();
    let order_lease = Uuid::new_v4();
    let job_uid = Uuid::new_v4();

    let default_id = ClaimWorkspaceOrderBindingInput {
        claim_id: None,
        workspace_order_lease: order_lease,
        correlation_id: None,
        writer_job_uid: Some(job_uid),
    };
    default_id.validate().unwrap();
    assert_eq!(default_id.resolved_claim_id(lease_token), lease_token);

    let explicit_id = Uuid::new_v4();
    let explicit = ClaimWorkspaceOrderBindingInput {
        claim_id: Some(explicit_id),
        workspace_order_lease: order_lease,
        correlation_id: None,
        writer_job_uid: Some(job_uid),
    };
    explicit.validate().unwrap();
    assert_eq!(explicit.resolved_claim_id(lease_token), explicit_id);

    assert!(ClaimWorkspaceOrderBindingInput {
        claim_id: Some(Uuid::nil()),
        workspace_order_lease: order_lease,
        correlation_id: None,
        writer_job_uid: Some(job_uid),
    }
    .validate()
    .is_err());
    assert!(ClaimWorkspaceOrderBindingInput {
        claim_id: None,
        workspace_order_lease: Uuid::nil(),
        correlation_id: None,
        writer_job_uid: Some(job_uid),
    }
    .validate()
    .is_err());
    assert!(ClaimWorkspaceOrderBindingInput {
        claim_id: None,
        workspace_order_lease: order_lease,
        correlation_id: None,
        writer_job_uid: Some(Uuid::nil()),
    }
    .validate()
    .is_err());
}

#[test]
fn claim_writes_immutable_workspace_binding_that_survives_stage_advance_lease_release() {
    let (store, service, clock) = test_service(1_797_000_000_000);
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");

    let enq = service
        .enqueue_backlog(enqueue_spec(
            "Bound workspace slice",
            10,
            "coding.task.execute",
            &["src/rust/runtime/forge-work/src/work_queue/types.rs"],
        ))
        .unwrap();

    let lease_token = Uuid::new_v4();
    let workspace_order_lease = Uuid::new_v4();
    let writer_job_uid = Uuid::new_v4();

    let claimed = service
        .claim_next_with_workspace_binding(
            "homelab",
            "forge_coding_worker:agy",
            lease_token,
            Some(600),
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease,
                correlation_id: None,
                writer_job_uid: Some(writer_job_uid),
            },
        )
        .unwrap()
        .expect("item must be claimed");
    assert_eq!(claimed.item.work_item_id, enq.item.work_item_id);
    assert_eq!(claimed.item.lease_token, Some(lease_token));
    assert!(claimed.item.lease_expires_at_ms.is_some());
    let binding = claimed
        .workspace_binding
        .expect("claim must return immutable workspace binding");
    assert_eq!(binding.claim_id, lease_token);
    assert_eq!(binding.work_item_id, enq.item.work_item_id);
    assert_eq!(binding.claimed_by, "forge_coding_worker:agy");
    assert_eq!(binding.workspace_order_lease, workspace_order_lease);
    assert_eq!(binding.writer_job_uid, Some(writer_job_uid));
    assert_eq!(binding.claimed_at_ms, 1_797_000_000_000);

    // Stage advance clears the active claim lease on work_items.
    clock.fetch_add(5_000, Ordering::SeqCst);
    let tree = "a".repeat(40);
    let advanced = service
        .advance_stage(AdvanceStageInput {
            work_item_id: claimed.item.work_item_id,
            expected_version: claimed.item.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree),
            candidate_commit_oid: None,
            now_unix_ms: 0,
        })
        .unwrap();
    assert_eq!(advanced.work_state, WorkState::Stage1Verify);
    assert_eq!(
        advanced.lease_token, None,
        "stage advance clears lease_token"
    );
    assert_eq!(
        advanced.lease_expires_at_ms, None,
        "stage advance clears lease_expires_at"
    );

    // The durable binding still joins claim_id <-> work_item_id <-> workspace_order_lease <-> writer_job_uid.
    assert_eq!(
        service.get_claim_workspace_binding(lease_token).unwrap(),
        Some(binding.clone())
    );
    assert_eq!(
        service
            .find_claim_binding_by_workspace_order(workspace_order_lease)
            .unwrap(),
        Some(binding.clone())
    );
    assert_eq!(
        service
            .find_claim_binding_by_writer_job_uid(writer_job_uid)
            .unwrap(),
        Some(binding.clone())
    );
    assert_eq!(
        service
            .list_claim_workspace_bindings(enq.item.work_item_id)
            .unwrap(),
        vec![binding.clone()]
    );

    // RLS boundary isolation: external view and foreign owner cannot read internal binding.
    let external_view = store.scoped_view("mission-control", VisibilityBoundary::External);
    assert_eq!(
        external_view
            .execute(WorkQueueRequest::GetClaimWorkspaceBinding {
                claim_id: lease_token
            })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBinding(None)
    );
    let other_owner = store.scoped_view("other-owner", VisibilityBoundary::Internal);
    assert_eq!(
        other_owner
            .execute(WorkQueueRequest::FindClaimBindingByWorkspaceOrder {
                workspace_order_lease
            })
            .unwrap(),
        WorkQueueResponse::ClaimWorkspaceBinding(None)
    );

    // Duplicate workspace_order_lease or writer_job_uid conflicts and rolls back the claim atomically.
    let second = service
        .enqueue_backlog(enqueue_spec("Second slice", 20, "coding.task.execute", &[]))
        .unwrap();
    let seq_before = service.current_claim_seq("homelab").unwrap();
    let dup_order_err = service
        .claim_next_with_workspace_binding(
            "homelab",
            "forge_coding_worker:agy",
            Uuid::new_v4(),
            Some(600),
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease,
                correlation_id: None,
                writer_job_uid: Some(Uuid::new_v4()),
            },
        )
        .unwrap_err();
    assert!(matches!(dup_order_err, WorkQueueError::Conflict(_)));
    let dup_job_err = service
        .claim_next_with_workspace_binding(
            "homelab",
            "forge_coding_worker:agy",
            Uuid::new_v4(),
            Some(600),
            ClaimWorkspaceOrderBindingInput {
                claim_id: None,
                workspace_order_lease: Uuid::new_v4(),
                correlation_id: None,
                writer_job_uid: Some(writer_job_uid),
            },
        )
        .unwrap_err();
    assert!(matches!(dup_job_err, WorkQueueError::Conflict(_)));

    // Second item remained queued and claim_seq did not advance on rolled-back conflicts.
    assert_eq!(
        service
            .get_work_item(second.item.work_item_id)
            .unwrap()
            .unwrap()
            .work_state,
        WorkState::Queued
    );
    assert_eq!(service.current_claim_seq("homelab").unwrap(), seq_before);
}

#[test]
fn percentile_cont_matches_postgres_linear_interpolation() {
    assert_eq!(percentile_cont(&[], 0.5), None);
    assert_eq!(percentile_cont(&[42.0], 0.95), Some(42.0));
    assert_eq!(percentile_cont(&[10.0, 30.0], 0.5), Some(20.0));
    assert_eq!(percentile_cont(&[60.0, 120.0, 180.0], 0.5), Some(120.0));
    let p95 = percentile_cont(&[10.0, 20.0, 30.0, 40.0, 50.0], 0.95).unwrap();
    assert!((p95 - 48.0).abs() < 1e-9);
}

#[test]
fn telemetry_views_compute_dora5_and_toc_gate_dwell_from_stage_facts_and_blocks() {
    let base_ms = 1_797_100_000_000i64;
    let (store, service, clock) = test_service(base_ms);
    enroll_worker(&store, "forge_coding_worker:agy", "coding.task.execute");

    // Empty project returns zeroed DORA-5 and TOC views.
    let empty_dora = service.read_dora_metrics("homelab").unwrap();
    assert_eq!(empty_dora.deployment_count, 0);
    assert_eq!(empty_dora.change_fail_percentage, None);
    let empty_toc = service.read_toc_telemetry("homelab", true).unwrap();
    assert!(empty_toc.wip_aging.is_empty());
    assert_eq!(empty_toc.authorization_gate_summary.total_gate_decisions, 0);

    // Unauthorized project is rejected fail-closed before store I/O.
    assert!(matches!(
        service.read_dora_metrics("other-project"),
        Err(WorkQueueError::Unauthorized(_))
    ));
    assert!(matches!(
        service.read_toc_telemetry("other-project", true),
        Err(WorkQueueError::Unauthorized(_))
    ));

    // Item 1: Feature deployed at t+120s (merged at t+60s -> 60s lead time),
    // hits Stage-4 QA failure block at t+150s + DefectRca -> failed deployment.
    let item1 = service
        .enqueue_backlog(enqueue_spec("Feature A", 10, "coding.task.execute", &[]))
        .unwrap()
        .item;
    let claimed1 = service
        .claim_next(
            "homelab",
            "forge_coding_worker:agy",
            Uuid::new_v4(),
            Some(600),
        )
        .unwrap()
        .unwrap()
        .item;
    let tree1 = "1".repeat(40);
    clock.store(base_ms + 30_000, Ordering::SeqCst);
    let s1 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: claimed1.work_item_id,
            expected_version: claimed1.version,
            target_state: WorkState::Stage1Verify,
            candidate_tree_sha: Some(tree1.clone()),
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 30_000,
        })
        .unwrap();
    clock.store(base_ms + 60_000, Ordering::SeqCst);
    service
        .record_stage_fact_simple(
            "homelab",
            &tree1,
            Some(s1.work_item_id),
            StageFact::Merged,
            "forge-ci",
            "ev://merged-1",
        )
        .unwrap();
    let s2 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s1.work_item_id,
            expected_version: s1.version,
            target_state: WorkState::Stage2Main,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 60_000,
        })
        .unwrap();
    service
        .record_stage_fact_simple(
            "homelab",
            &tree1,
            Some(s2.work_item_id),
            StageFact::MainEmbeddedPassed,
            "forge-ci",
            "ev://main-1",
        )
        .unwrap();
    let s3 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s2.work_item_id,
            expected_version: s2.version,
            target_state: WorkState::Stage3Rc,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 70_000,
        })
        .unwrap();
    // Open an authorization_gate block at t+70s and resolve at t+100s (30s wait dwell).
    // WorkState MUST stay `stage3_rc` (authorization_wait is NEVER a state).
    clock.store(base_ms + 70_000, Ordering::SeqCst);
    let gate1 = service
        .open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: s3.work_item_id,
            correlation_id: None,
            transition: "stage3_rc->stage4_qa".into(),
            to_state: Some(WorkState::Stage4Qa),
            block_kind: BlockKind::AuthorizationGate,
            rule_id: "gate.release_signoff".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://rc-1".into()),
            resolution: Some("awaiting owner approval".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 70_000,
        })
        .unwrap();
    assert_eq!(
        service
            .get_work_item(s3.work_item_id)
            .unwrap()
            .unwrap()
            .work_state,
        WorkState::Stage3Rc
    );
    clock.store(base_ms + 100_000, Ordering::SeqCst);
    service
        .resolve_block_decision(gate1.decision_id, "leonardo", Some("approved".into()))
        .unwrap();
    service
        .record_stage_fact_simple(
            "homelab",
            &tree1,
            Some(s3.work_item_id),
            StageFact::RcPassed,
            "forge-rc-smoke",
            "ev://rc-1",
        )
        .unwrap();
    let s4 = service
        .advance_stage(AdvanceStageInput {
            work_item_id: s3.work_item_id,
            expected_version: s3.version,
            target_state: WorkState::Stage4Qa,
            candidate_tree_sha: None,
            candidate_commit_oid: None,
            now_unix_ms: base_ms + 110_000,
        })
        .unwrap();
    clock.store(base_ms + 120_000, Ordering::SeqCst);
    service
        .record_stage_fact_simple(
            "homelab",
            &tree1,
            Some(s4.work_item_id),
            StageFact::Deployed,
            "forge-release-publisher",
            "ev://deploy-1",
        )
        .unwrap();
    // Stage-4 QA failure block + DefectRca
    clock.store(base_ms + 150_000, Ordering::SeqCst);
    service
        .open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: s4.work_item_id,
            correlation_id: None,
            transition: "stage4_qa->done".into(),
            to_state: Some(WorkState::Done),
            block_kind: BlockKind::StageFailure,
            rule_id: "qa.live".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://qa-fail-1".into()),
            resolution: Some("fix regression".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 150_000,
        })
        .unwrap();
    store.seed_defect_rca(TelemetryDefectRcaRecord {
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        work_item_id: Some(item1.work_item_id),
        candidate_tree_sha: Some(tree1),
        caught_at_stage: "stage4_qa".into(),
        expected_catch_stage: "stage1_verify".into(),
        defect_codes: vec!["IMP-01".into(), "TST-03".into()],
    });

    // Item 2: Defect repair (work_kind = Defect -> rework) merged at t+240s, deployed at t+360s
    // (120s lead time, recovers Item 1 failure in 240s!), settled Done at t+370s.
    let mut repair_spec = enqueue_spec("Repair A", 5, "coding.task.execute", &[]);
    repair_spec.work_kind = WorkItemKind::Defect;
    clock.store(base_ms + 200_000, Ordering::SeqCst);
    let item2 = service.enqueue_backlog(repair_spec).unwrap().item;
    let tree2 = "2".repeat(40);
    clock.store(base_ms + 240_000, Ordering::SeqCst);
    service
        .record_stage_fact_simple(
            "homelab",
            &tree2,
            Some(item2.work_item_id),
            StageFact::Merged,
            "forge-ci",
            "ev://merged-2",
        )
        .unwrap();
    clock.store(base_ms + 360_000, Ordering::SeqCst);
    service
        .record_stage_fact_simple(
            "homelab",
            &tree2,
            Some(item2.work_item_id),
            StageFact::Deployed,
            "forge-release-publisher",
            "ev://deploy-2",
        )
        .unwrap();

    // Item 3: Queued item holding an OPEN authorization_gate block from t+300s (100s open dwell at t+400s).
    clock.store(base_ms + 280_000, Ordering::SeqCst);
    let item3 = service
        .enqueue_backlog(enqueue_spec("Feature B", 20, "coding.task.execute", &[]))
        .unwrap()
        .item;
    clock.store(base_ms + 300_000, Ordering::SeqCst);
    let open_gate = service
        .open_block_decision(OpenBlockDecisionInput {
            decision_id: None,
            work_item_id: item3.work_item_id,
            correlation_id: None,
            transition: "queued->in_progress".into(),
            to_state: Some(WorkState::InProgress),
            block_kind: BlockKind::AuthorizationGate,
            rule_id: "gate.budget".into(),
            policy_version: "sdlc-v1".into(),
            evidence_ref: Some("ev://budget".into()),
            resolution: Some("awaiting signoff".into()),
            metadata: empty_metadata(),
            now_unix_ms: base_ms + 300_000,
        })
        .unwrap();

    clock.store(base_ms + 400_000, Ordering::SeqCst);

    // Assert all DORA-5 metrics
    let dora = service.read_dora_metrics("homelab").unwrap();
    assert_eq!(dora.deployment_count, 2);
    assert!((dora.active_span_days - 1.0).abs() < 1e-9);
    assert!((dora.deployment_frequency_per_day - 2.0).abs() < 1e-9);
    assert!((dora.lead_time_seconds_avg.unwrap() - 90.0).abs() < 1e-9);
    assert!((dora.lead_time_seconds_p50.unwrap() - 90.0).abs() < 1e-9);
    assert_eq!(dora.failed_deployment_count, 1);
    assert!((dora.change_fail_percentage.unwrap() - 50.0).abs() < 1e-9);
    assert_eq!(dora.recovered_failure_count, 1);
    assert!((dora.failed_deployment_recovery_seconds_avg.unwrap() - 240.0).abs() < 1e-9);
    assert!((dora.failed_deployment_recovery_seconds_p50.unwrap() - 240.0).abs() < 1e-9);
    assert_eq!(dora.rework_deployment_count, 2);
    assert!((dora.deployment_rework_rate_percentage.unwrap() - 100.0).abs() < 1e-9);

    // Assert TOC WIP aging + authorization-gate dwell (all + open-only) + defect escapes.
    let toc_all = service.read_toc_telemetry("homelab", true).unwrap();
    assert_eq!(toc_all.authorization_gate_summary.total_gate_decisions, 2);
    assert_eq!(toc_all.authorization_gate_summary.open_gate_decisions, 1);
    assert_eq!(
        toc_all.authorization_gate_summary.resolved_gate_decisions,
        1
    );
    assert!((toc_all.authorization_gate_summary.total_wait_dwell_seconds - 130.0).abs() < 1e-9);
    assert!(
        (toc_all
            .authorization_gate_summary
            .avg_wait_dwell_seconds
            .unwrap()
            - 65.0)
            .abs()
            < 1e-9
    );
    assert!(
        (toc_all
            .authorization_gate_summary
            .max_wait_dwell_seconds
            .unwrap()
            - 100.0)
            .abs()
            < 1e-9
    );
    assert_eq!(toc_all.authorization_gate_dwell.len(), 2);
    assert!(toc_all
        .wip_aging
        .iter()
        .all(|row| !row.work_state.is_terminal()));
    assert_eq!(toc_all.defect_escapes.len(), 2);
    assert!(toc_all
        .defect_escapes
        .iter()
        .all(|e| e.defect_count == 1 && e.escaped_count == 1));

    let toc_open = service.read_toc_telemetry("homelab", false).unwrap();
    assert_eq!(toc_open.authorization_gate_dwell.len(), 1);
    assert_eq!(
        toc_open.authorization_gate_dwell[0].decision_id,
        open_gate.decision_id
    );
    assert!(toc_open.authorization_gate_dwell[0].is_open);
    assert!((toc_open.authorization_gate_dwell[0].wait_dwell_seconds - 100.0).abs() < 1e-9);
}
