//! Slice 2 unit tests: coding + peer-review lifecycles and `OutboxRelay` over `MemoryKernelStore`.

use super::bridge_coding::{
    build_coding_accept, build_coding_cancel, build_coding_checkpoint, build_coding_claim_spec,
    build_coding_publish, build_coding_resume, build_coding_start, normalize_kernel_key,
    CodingPublishSpec, CodingStartSpec, DEFAULT_CODING_LEASE_TTL_SECS,
};
use super::bridge_review::{
    build_parent_review_decision, build_review_claim_spec, build_review_finish, build_review_start,
    ParentReviewDecisionSpec, ReviewFinishSpec, ReviewStartSpec,
};
use super::memory::MemoryKernelStore;
use super::port::{KernelStoreRequest, KernelStoreResponse};
use super::relay::KernelOutboxAdapter;
use super::types::{
    KernelError, OrchestrationStatus, OutboxWakeup, SubEventPayload, VisibilityBoundary,
};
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
    let claim_spec = build_coding_claim_spec(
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
        repair_target: None,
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
    assert_eq!(
        after_repair.head.assigned_queue.as_deref(),
        Some("coding.muse")
    );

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
    let (c_start, c_art, _) = build_coding_start(CodingStartSpec {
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
            artifact: c_art,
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

#[test]
fn finding2_external_boundary_cannot_load_internal_artifact_by_known_digest() {
    let internal = MemoryKernelStore::new("leo", VisibilityBoundary::Internal);
    let external = internal.with_boundary(VisibilityBoundary::External);

    let int_task = Uuid::new_v4();
    let (int_cmd, int_art, _) = build_coding_start(CodingStartSpec {
        task_id: int_task,
        coding_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Internal secret prompt".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: None,
        prompt: "SECRET INTERNAL PROMPT".into(),
        acceptance_criteria: "Private criteria".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-int-art".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    let int_sha = int_art.as_ref().unwrap().sha256.clone();
    internal
        .execute(KernelStoreRequest::Start {
            command: int_cmd,
            artifact: int_art,
            wakeup: None,
            now_unix_ms: 1_797_000_000_000,
        })
        .unwrap();

    let ext_task = Uuid::new_v4();
    let (ext_cmd, ext_art, _) = build_coding_start(CodingStartSpec {
        task_id: ext_task,
        coding_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "External prompt".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "plan".into(),
        agent_profile: "muse".into(),
        task_kind: "feature".into(),
        recipe_digest: "b".repeat(64),
        policy_digest: None,
        prompt: "PUBLIC EXTERNAL PROMPT".into(),
        acceptance_criteria: "External criteria".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-ext-art".into(),
        visibility_boundary: VisibilityBoundary::External,
    })
    .unwrap();
    let ext_sha = ext_art.as_ref().unwrap().sha256.clone();
    internal
        .execute(KernelStoreRequest::Start {
            command: ext_cmd,
            artifact: ext_art,
            wakeup: None,
            now_unix_ms: 1_797_000_001_000,
        })
        .unwrap();

    // External boundary must NOT read the internal artifact even when knowing its exact digest.
    let loaded_int = external
        .execute(KernelStoreRequest::LoadArtifact { sha256: int_sha })
        .unwrap();
    assert!(
        matches!(loaded_int, KernelStoreResponse::ArtifactLoaded(None)),
        "external reader must not load internal artifact, got {loaded_int:?}"
    );

    // External boundary CAN read its own external artifact.
    let loaded_ext = external
        .execute(KernelStoreRequest::LoadArtifact { sha256: ext_sha })
        .unwrap();
    assert!(matches!(
        loaded_ext,
        KernelStoreResponse::ArtifactLoaded(Some(_))
    ));
}

#[test]
fn finding6_coding_lease_ttl_matches_legacy_60s_and_renew_is_monotonic() {
    assert_eq!(
        DEFAULT_CODING_LEASE_TTL_SECS, 60,
        "coding lease TTL must match legacy 60s instead of 300s"
    );

    let store = MemoryKernelStore::new("leo", VisibilityBoundary::Internal);
    let task_id = Uuid::new_v4();
    let t0 = 1_797_000_000_000i64;
    let (start_cmd, start_art, _) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Monotonic renewal".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: None,
        prompt: "p".into(),
        acceptance_criteria: "a".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-f6".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: start_art,
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    let tok = Uuid::new_v4();
    let claim_spec = build_coding_claim_spec("codex", "w1", Uuid::new_v4(), tok, 60, t0);
    store
        .execute(KernelStoreRequest::ClaimById {
            correlation_id: task_id,
            spec: claim_spec,
        })
        .unwrap();

    // Later renewal extends expiry to t0 + 90_000.
    let KernelStoreResponse::LeaseRenewed(Some(later)) = store
        .execute(KernelStoreRequest::RenewLease {
            correlation_id: task_id,
            lease_token: tok,
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 30_000,
        })
        .unwrap()
    else {
        panic!("expected renewal");
    };
    assert_eq!(later.lease_expires_at_ms, Some(t0 + 90_000));

    // Delayed earlier renewal (now = t0 + 10_000, ttl = 60 -> t0 + 70_000) must NOT shorten expiry.
    let KernelStoreResponse::LeaseRenewed(Some(after_delayed)) = store
        .execute(KernelStoreRequest::RenewLease {
            correlation_id: task_id,
            lease_token: tok,
            lease_ttl_secs: 60,
            now_unix_ms: t0 + 10_000,
        })
        .unwrap()
    else {
        panic!("expected monotonic renewal");
    };
    assert_eq!(
        after_delayed.lease_expires_at_ms,
        Some(t0 + 90_000),
        "delayed renewal must never shorten lease_expires_at"
    );
}

#[test]
fn finding7_claim_replay_after_takeover_or_expiry_rejects_with_conflict() {
    let store = MemoryKernelStore::new("leo", VisibilityBoundary::Internal);
    let task_id = Uuid::new_v4();
    let t0 = 1_797_000_000_000i64;
    let (start_cmd, start_art, _) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Takeover claim replay".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: None,
        prompt: "p".into(),
        acceptance_criteria: "a".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-f7".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: start_art,
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    // Worker 1 claims task_id.
    let att1 = Uuid::new_v4();
    let tok1 = Uuid::new_v4();
    let spec1 = build_coding_claim_spec("codex", "worker-1", att1, tok1, 60, t0);
    let KernelStoreResponse::Claimed(Some(c1)) = store
        .execute(KernelStoreRequest::ClaimById {
            correlation_id: task_id,
            spec: spec1.clone(),
        })
        .unwrap()
    else {
        panic!("worker-1 claim");
    };
    assert_eq!(c1.head.lease_token, Some(tok1));

    // After lease expiry (t0 + 61_000), worker 1's stale retry must Conflict, not replay.
    let mut expired_retry = spec1.clone();
    expired_retry.now_unix_ms = t0 + 61_000;
    let expired_res = store.execute(KernelStoreRequest::ClaimById {
        correlation_id: task_id,
        spec: expired_retry,
    });
    assert!(
        matches!(expired_res, Err(KernelError::Conflict(_))),
        "expired claim replay must return Conflict, got {expired_res:?}"
    );

    // Worker 2 takes over at t0 + 62_000.
    let att2 = Uuid::new_v4();
    let tok2 = Uuid::new_v4();
    let spec2 = build_coding_claim_spec("codex", "worker-2", att2, tok2, 60, t0 + 62_000);
    let KernelStoreResponse::Claimed(Some(c2)) = store
        .execute(KernelStoreRequest::ClaimById {
            correlation_id: task_id,
            spec: spec2,
        })
        .unwrap()
    else {
        panic!("worker-2 takeover");
    };
    assert_eq!(c2.head.lease_token, Some(tok2));

    // Worker 1 retries original ClaimById AND ClaimNext: must Conflict, never return tok2!
    let mut superseded_retry = spec1;
    superseded_retry.now_unix_ms = t0 + 65_000;
    let by_id = store.execute(KernelStoreRequest::ClaimById {
        correlation_id: task_id,
        spec: superseded_retry.clone(),
    });
    assert!(
        matches!(by_id, Err(KernelError::Conflict(_))),
        "superseded ClaimById replay must Conflict, got {by_id:?}"
    );
    let next = store.execute(KernelStoreRequest::ClaimNext(superseded_retry));
    assert!(
        matches!(next, Err(KernelError::Conflict(_))),
        "superseded ClaimNext replay must Conflict, got {next:?}"
    );
}

#[test]
fn finding8_kernel_store_rejects_invalid_outbox_delivery_payload_before_enqueue() {
    let store = MemoryKernelStore::new("leo", VisibilityBoundary::Internal);
    let task_id = Uuid::new_v4();
    let (start_cmd, _, _) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Bad wakeup".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: None,
        prompt: "p".into(),
        acceptance_criteria: "a".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-f8".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    let bad_wakeup = OutboxWakeup {
        stream_name: "FORGE_TASKS".into(),
        subject: "forge.tasks.dispatch.codex".into(),
        payload: json!({"not_a_delivery_event": true}),
    };
    let res = store.execute(KernelStoreRequest::Start {
        command: start_cmd,
        artifact: None,
        wakeup: Some(bad_wakeup),
        now_unix_ms: 1_797_000_000_000,
    });
    assert!(
        matches!(res, Err(KernelError::Validation(_))),
        "incompatible outbox delivery payload must be rejected before enqueue, got {res:?}"
    );
}

#[test]
fn finding9_long_control_idempotency_keys_do_not_collide_under_normalization() {
    let key_a = format!("{}a", "k".repeat(127));
    let key_b = format!("{}b", "k".repeat(127));
    assert_eq!(key_a.len(), 128);
    assert_eq!(key_b.len(), 128);

    let norm_a = normalize_kernel_key("resume", &key_a);
    let norm_b = normalize_kernel_key("resume", &key_b);
    assert!(norm_a.len() <= 128 && norm_b.len() <= 128);
    assert_ne!(
        norm_a, norm_b,
        "distinct 128-byte keys must not collapse under truncation"
    );

    let space_key = normalize_kernel_key("resume", "foo bar");
    let under_key = normalize_kernel_key("resume", "foo_bar");
    assert_ne!(
        space_key, under_key,
        "distinct keys differing in punctuation vs underscore must not collide"
    );

    // End-to-end check: two resumes on the same task with 128-byte keys sharing 127-byte prefix
    // must commit two distinct transitions and emit two outbox wakeups (no false replay).
    let store = MemoryKernelStore::new("leo", VisibilityBoundary::Internal);
    let task_id = Uuid::new_v4();
    let t0 = 1_797_000_000_000i64;
    let (start_cmd, start_art, _) = build_coding_start(CodingStartSpec {
        task_id,
        coding_event_id: Uuid::new_v4(),
        owner_id: "leo".into(),
        project_alias: "homelab".into(),
        title: "Long key resumes".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        task_kind: "feature".into(),
        recipe_digest: "a".repeat(64),
        policy_digest: None,
        prompt: "p".into(),
        acceptance_criteria: "a".into(),
        defect: None,
        actor_id: "leo".into(),
        idempotency_key: "submit-f9".into(),
        visibility_boundary: VisibilityBoundary::Internal,
    })
    .unwrap();
    store
        .execute(KernelStoreRequest::Start {
            command: start_cmd,
            artifact: start_art,
            wakeup: None,
            now_unix_ms: t0,
        })
        .unwrap();

    let (cmd1, w1) = build_coding_resume(
        task_id,
        Uuid::new_v4(),
        "implement",
        "codex",
        "leo",
        &key_a,
        None,
    )
    .unwrap();
    let KernelStoreResponse::Committed(r1) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: 1,
            expected_last_seq: 1,
            command: cmd1,
            artifact: None,
            wakeup: Some(w1),
            now_unix_ms: t0 + 1_000,
        })
        .unwrap()
    else {
        panic!("first resume");
    };
    assert!(!r1.replayed);

    let (cmd2, w2) = build_coding_resume(
        task_id,
        Uuid::new_v4(),
        "implement",
        "codex",
        "leo",
        &key_b,
        None,
    )
    .unwrap();
    let KernelStoreResponse::Committed(r2) = store
        .execute(KernelStoreRequest::Transition {
            correlation_id: task_id,
            expected_version: r1.head.version,
            expected_last_seq: r1.head.last_seq,
            command: cmd2,
            artifact: None,
            wakeup: Some(w2),
            now_unix_ms: t0 + 2_000,
        })
        .unwrap()
    else {
        panic!("second resume");
    };
    assert!(
        !r2.replayed,
        "second distinct 128-byte resume key must NOT replay the first transition"
    );
    assert_eq!(r2.head.last_seq, 3);
}
