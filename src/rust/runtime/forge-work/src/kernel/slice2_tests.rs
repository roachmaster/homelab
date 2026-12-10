//! Slice 2 unit tests: coding + peer-review lifecycles and `OutboxRelay` over `MemoryKernelStore`.

use super::bridge_coding::{
    build_coding_accept, build_coding_cancel, build_coding_checkpoint, build_coding_claim_spec,
    build_coding_publish, build_coding_start, CodingPublishSpec, CodingStartSpec,
};
use super::bridge_review::{
    build_parent_review_decision, build_review_claim_spec, build_review_finish, build_review_start,
    ParentReviewDecisionSpec, ReviewFinishSpec, ReviewStartSpec,
};
use super::memory::MemoryKernelStore;
use super::port::{KernelStoreRequest, KernelStoreResponse};
use super::relay::KernelOutboxAdapter;
use super::types::{OrchestrationStatus, SubEventPayload, VisibilityBoundary};
use crate::decision_requests::ReviewDecision;
use crate::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt,
};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct RecordingPublisher {
    published: Arc<Mutex<Vec<DeliveryEvent>>>,
    seq: Arc<AtomicU64>,
}

impl IoClient for RecordingPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        let stream = event.stream().to_string();
        self.published.lock().unwrap().push(event);
        let next = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(PublishReceipt {
            stream,
            sequence: next,
        })
    }
}

#[test]
fn coding_repair_and_review_lifecycle_round_trips_through_outbox_relay() {
    let now = Arc::new(AtomicI64::new(1_700_000_000_000));
    let clock_ref = Arc::clone(&now);
    let store = MemoryKernelStore::new("leo", VisibilityBoundary::Internal);
    let adapter = KernelOutboxAdapter::with_session_and_clock(
        store.clone(),
        Uuid::new_v4(),
        30,
        Arc::new(move || clock_ref.load(Ordering::SeqCst)),
    );
    let publisher = RecordingPublisher::default();
    let relay = OutboxRelay::new(adapter, publisher.clone());

    let task_id = Uuid::new_v4();
    let submit_ev_id = Uuid::new_v4();
    let (start_cmd, start_art, start_wakeup) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id: submit_ev_id,
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Wire Slice 2 onto PgKernelStore".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: Some("b".repeat(64)),
        prompt: "Wire coding, review, and forge-event-relay.".into(),
        acceptance_criteria: "All gates green.".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-slice2".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();

    let KernelStoreResponse::Committed(admitted) = store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: start_art,
            wakeup: Some(start_wakeup),
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert_eq!(admitted.head.status, OrchestrationStatus::Queued);

    // 1. OutboxRelay drains the FORGE_TASKS wakeup using exact coding_event_id (`Nats-Msg-Id`).
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);
    {
        let sent = publisher.published.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].event_id, submit_ev_id);
        assert_eq!(
            sent[0].kind,
            DeliveryKind::TaskDispatch {
                task_id,
                profile: "codex".into()
            }
        );
    }

    // 2. Worker claims exact task via ClaimById, renews lease, checkpoints, and publishes.
    let attempt_1 = Uuid::new_v4();
    let token_1 = Uuid::new_v4();
    now.fetch_add(1_000, Ordering::SeqCst);
    let claim_spec =
        build_coding_claim_spec(
            "codex",
            "worker-1",
            attempt_1,
            token_1,
            60,
            now.load(Ordering::SeqCst),
        );
    let KernelStoreResponse::Claimed(Some(claimed_1)) = store
        .execute(KernelStoreRequest::ClaimById {
            correlation_id: task_id,
            spec: claim_spec,
        })
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert_eq!(claimed_1.head.status, OrchestrationStatus::Leased);
    assert_eq!(claimed_1.head.lease_token, Some(token_1));

    // Routine heartbeat RenewLease extends expiry without advancing version or last_seq.
    now.fetch_add(5_000, Ordering::SeqCst);
    let KernelStoreResponse::LeaseRenewed(Some(renewed)) = store
        .execute(KernelStoreRequest::RenewLease {
            correlation_id: task_id,
            lease_token: token_1,
            lease_ttl_secs: 120,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected LeaseRenewed(Some)");
    };
    assert_eq!(renewed.version, claimed_1.head.version);
    assert_eq!(renewed.last_seq, claimed_1.head.last_seq);
    assert!(renewed.lease_expires_at_ms > claimed_1.head.lease_expires_at_ms);

    // Wrong token returns LeaseRenewed(None) cleanly.
    let KernelStoreResponse::LeaseRenewed(wrong_tok) = store
        .execute(KernelStoreRequest::RenewLease {
            correlation_id: task_id,
            lease_token: Uuid::new_v4(),
            lease_ttl_secs: 60,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected LeaseRenewed");
    };
    assert!(wrong_tok.is_none());

    let ckpt = build_coding_checkpoint(
        Uuid::new_v4(),
        "worker-1",
        token_1,
        1,
        "compiled forge-work + forge-postgres",
        &format!("{attempt_1}:1"),
        None,
    );
    let KernelStoreResponse::Committed(after_ckpt) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: renewed.version,
            expected_last_seq: renewed.last_seq,
            command: ckpt,
            artifact: None,
            wakeup: None,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };

    let manifest = json!({"candidate_commit": "1".repeat(40), "files_changed": 12});
    let usage = json!({
        "input_tokens": 2400,
        "output_tokens": 900,
        "latency_ms": 4200,
        "model": "gpt-5"
    });
    let (pub_cmd, pub_art) = build_coding_publish(CodingPublishSpec {
        sub_event_id: Uuid::new_v4(),
        attempt_id: attempt_1,
        attempt_token: token_1,
        worker_id: "worker-1",
        mode: "implement",
        review_required: true,
        outcome: "succeeded",
        summary: "Slice 2 candidate ready for review",
        failure_cause: None,
        result_revision: Some("1".repeat(40)),
        manifest_json: Some(&manifest),
        usage_json: Some(&usage),
    })
    .unwrap();
    let KernelStoreResponse::Committed(after_pub) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: after_ckpt.head.version,
            expected_last_seq: after_ckpt.head.last_seq,
            command: pub_cmd,
            artifact: pub_art,
            wakeup: None,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected Committed");
    };
    assert_eq!(after_pub.head.status, OrchestrationStatus::Blocked);

    // 3. Spawn child PeerReview, exercise `waiting_hosted` poll, then finish with findings.
    let review_1 = Uuid::new_v4();
    let rev_start = build_review_start(ReviewStartSpec {
        review_id: review_1,
        task_id,
        sub_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        phase: "hosted".into(),
        base_revision: Some("c885d26dcf16cf59aa7bf14229971d537f5a09c9".into()),
        attempt_id: Some(attempt_1),
        actor_id: "worker-1".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    });
    store
        .execute(KernelStoreRequest::Start {
            command: rev_start,
            artifact: None,
            wakeup: None,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap();

    // First poll: claim and return `waiting_hosted` -> child stays non-terminal Queued!
    let rev_tok_a = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(rev_claimed_a)) = store
        .execute(KernelStoreRequest::ClaimById {
            correlation_id: review_1,
            spec: build_review_claim_spec(
                "reconciler-1",
                rev_tok_a,
                60,
                now.load(Ordering::SeqCst),
            ),
        })
        .unwrap()
    else {
        panic!("expected review claim A");
    };
    let waiting_outcome = json!({
        "disposition": "awaiting_review",
        "summary": "checks still running"
    });
    let (wait_cmds, _) = build_review_finish(ReviewFinishSpec {
        review_id: review_1,
        lease_token: rev_tok_a,
        actor_id: "reconciler-1",
        outcome: &waiting_outcome,
        receipt_status: "waiting_hosted",
    })
    .unwrap();
    assert_eq!(wait_cmds.len(), 1);
    let KernelStoreResponse::Committed(after_wait) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: review_1,
            expected_version: rev_claimed_a.head.version,
            expected_last_seq: rev_claimed_a.head.last_seq,
            command: wait_cmds.into_iter().next().unwrap(),
            artifact: None,
            wakeup: None,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected waiting_hosted commit");
    };
    assert_eq!(after_wait.head.status, OrchestrationStatus::Queued);

    // Second poll: claim again and finish with 1 repair finding -> child completes cleanly.
    let rev_tok_b = Uuid::new_v4();
    let KernelStoreResponse::Claimed(Some(rev_claimed_b)) = store
        .execute(KernelStoreRequest::ClaimById {
            correlation_id: review_1,
            spec: build_review_claim_spec(
                "reconciler-1",
                rev_tok_b,
                60,
                now.load(Ordering::SeqCst),
            ),
        })
        .unwrap()
    else {
        panic!("expected review claim B");
    };
    let repair_outcome = json!({
        "disposition": "repair",
        "summary": "wrap line 88",
        "candidate_commit": "1".repeat(40),
        "findings": [{"finding_id": "F1", "status": "open", "message": "wrap to 100 cols"}]
    });
    let (fin_cmds, fin_art) = build_review_finish(ReviewFinishSpec {
        review_id: review_1,
        lease_token: rev_tok_b,
        actor_id: "reconciler-1",
        outcome: &repair_outcome,
        receipt_status: "repair",
    })
    .unwrap();
    assert_eq!(fin_cmds.len(), 2);
    let mut rev_head = rev_claimed_b.head;
    let mut first_art = fin_art;
    for cmd in fin_cmds {
        let KernelStoreResponse::Committed(step) = store
            .execute(KernelStoreRequest::Transition {
                correlation_id: review_1,
                expected_version: rev_head.version,
                expected_last_seq: rev_head.last_seq,
                command: cmd,
                artifact: first_art.take(),
                wakeup: None,
                now_unix_ms: now.load(Ordering::SeqCst),
            })
            .unwrap()
        else {
            panic!("expected review finish step");
        };
        rev_head = step.head;
    }
    assert_eq!(rev_head.status, OrchestrationStatus::Succeeded);

    // 4. Owner `review_decide(Repair)` re-queues parent onto `coding.muse` and emits new wakeup!
    let repair_ev_id = Uuid::new_v4();
    let plan = build_parent_review_decision(ParentReviewDecisionSpec {
        task_id,
        review_id: review_1,
        coding_event_id: repair_ev_id,
        owner_id: "leo",
        project_alias: "homelab",
        decision: ReviewDecision::Repair,
        agent_profile: "muse",
        note: "Fix formatting on line 88",
        actor_id: "leo",
        idempotency_key: "decide-repair-1",
        retry_review_id: None,
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    let KernelStoreResponse::Committed(after_repair) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: after_pub.head.version,
            expected_last_seq: after_pub.head.last_seq,
            command: plan.parent_transition,
            artifact: None,
            wakeup: plan.parent_wakeup,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected repair transition");
    };
    assert_eq!(after_repair.head.status, OrchestrationStatus::Queued);
    assert_eq!(after_repair.head.assigned_queue.as_deref(), Some("coding.muse"));

    // Relay publishes the repair wakeup to `forge.tasks.dispatch.muse`, then prunes rows.
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 2);

    // 5. Final owner `accept` marks parent Succeeded while preserving `sub_events` history.
    let accept_cmd = build_coding_accept(
        Uuid::new_v4(),
        "leo",
        "accept-final",
        "All checks green",
        Some("2".repeat(40)),
    );
    let KernelStoreResponse::Committed(final_commit) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: after_repair.head.version,
            expected_last_seq: after_repair.head.last_seq,
            command: accept_cmd,
            artifact: None,
            wakeup: None,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected accept commit");
    };
    assert_eq!(final_commit.head.status, OrchestrationStatus::Succeeded);

    // Cancel helper check on a separate queued task.
    let cancel_task = Uuid::new_v4();
    let (c_start, _, _) = build_coding_start(CodingStartSpec {
        task_id: cancel_task,
        coding_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Cancelled task".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "plan".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "c".repeat(64),
        policy_digest: None,
        prompt: "Plan X".into(),
        acceptance_criteria: "None".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-cancel".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    store
        .execute(KernelStoreRequest::Start {
            command: c_start,
            artifact: None,
            wakeup: None,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap();
    let KernelStoreResponse::Committed(cancelled) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: cancel_task,
            expected_version: 1,
            expected_last_seq: 1,
            command: build_coding_cancel(Uuid::new_v4(), "leo", "cancel-1", "operator_request"),
            artifact: None,
            wakeup: None,
            now_unix_ms: now.load(Ordering::SeqCst),
        })
        .unwrap()
    else {
        panic!("expected cancel commit");
    };
    assert_eq!(cancelled.head.status, OrchestrationStatus::Cancelled);
    assert!(matches!(
        cancelled.event.payload,
        SubEventPayload::LifecycleCancelled { .. }
    ));
}
