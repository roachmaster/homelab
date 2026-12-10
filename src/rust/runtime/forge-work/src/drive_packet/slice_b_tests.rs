//! Offline unit tests for Slice B Drive packet claiming (`drive.packet.claim`),
//! manifest artifact verification, terminal settlement (`drive.packet.settle`),
//! idempotent replay, lease fencing, and atomic `FORGE_WORKSPACES` return wakeups on `main`.

use super::{
    decode, decode_claim_response, decode_settled_response, destination, dispatch_response,
    encode_claim_request, encode_settle_request, handles, DrivePacketClaimDisposition,
    DrivePacketClaimInput, DrivePacketDispatchPort, DrivePacketError, DrivePacketKind,
    DrivePacketRoute, DrivePacketService, DrivePacketSettleInput, DrivePacketSettleOutcome,
    DrivePacketStepLog, KernelOutboxAdapter, DRIVE_PACKET_CLAIM_DESTINATION,
    DRIVE_PACKET_RECEIPT_MEDIA_TYPE, DRIVE_PACKET_SETTLE_DESTINATION,
};
use crate::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, WORKSPACE_STREAM,
    WORKSPACE_SUBJECT,
};
use crate::kernel::{
    KernelStoreRequest, KernelStoreResponse, MemoryKernelStore, OrchestrationStatus,
    VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct MultiStreamSpyPublisher(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for MultiStreamSpyPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: Self::Request) -> Result<Self::Response, Self::Error> {
        let stream = event.stream().to_string();
        let mut guard = self.0.lock().unwrap();
        guard.push(event);
        Ok(PublishReceipt {
            stream,
            sequence: u64::try_from(guard.len()).unwrap(),
        })
    }
}

fn fixture(
    now_ms: Arc<Mutex<i64>>,
) -> (
    DrivePacketService<MemoryKernelStore>,
    MemoryKernelStore,
    MemoryKernelStore,
) {
    let external = MemoryKernelStore::new("mission-control", VisibilityBoundary::External);
    let internal = external.with_boundary(VisibilityBoundary::Internal);
    let clock = {
        let now_ms = Arc::clone(&now_ms);
        Arc::new(move || *now_ms.lock().unwrap())
    };
    let svc = DrivePacketService::with_clock(
        "mission-control",
        BTreeSet::from(["homelab".to_string()]),
        external.clone(),
        clock,
    )
    .unwrap();
    (svc, external, internal)
}

fn notify_body(req_id: &str, idem: &str, kind: &str, target_branch: Option<&str>) -> Value {
    json!({
        "kind": "drive_packet_notify",
        "request_id": req_id,
        "project_alias": "homelab",
        "packet_kind": kind,
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-b",
        "patch_file_name": "slice-b.patch",
        "manifest_file_name": "IMPLEMENTATION_MANIFEST",
        "packet_sha256": "d".repeat(64),
        "base_revision": "ee58a1399edcca5fe5e2625ec973c2f9cab648a4",
        "target_branch": target_branch,
        "summary": "Execute Slice B Mac mini drive ingest flow",
        "idempotency_key": idem,
    })
}

#[test]
fn claim_and_settle_main_update_enqueues_workspace_wake_and_enforces_fences() {
    assert!(handles(DRIVE_PACKET_CLAIM_DESTINATION));
    assert!(handles(DRIVE_PACKET_SETTLE_DESTINATION));
    assert_eq!(
        destination(DRIVE_PACKET_CLAIM_DESTINATION).unwrap(),
        DrivePacketRoute::Claim
    );
    assert_eq!(
        destination(DRIVE_PACKET_SETTLE_DESTINATION).unwrap(),
        DrivePacketRoute::Settle
    );

    let now_ms = Arc::new(Mutex::new(1_796_920_000_000i64));
    let (svc, external_store, relay_store) = fixture(Arc::clone(&now_ms));

    // 1. Admit a PullRequest packet targeting `main`.
    let notify_cmd = decode(
        DrivePacketRoute::Notify,
        "req-notify-main",
        &notify_body(
            "req-notify-main",
            "idem-main-1",
            "pull_request",
            Some("main"),
        ),
    )
    .unwrap();
    let accepted = svc
        .dispatch(DrivePacketRoute::Notify, "req-notify-main", notify_cmd)
        .unwrap();

    // Drain initial FORGE_TASKS dispatch outbox row.
    let adapter = KernelOutboxAdapter::new(relay_store);
    let spy = MultiStreamSpyPublisher::default();
    let relay = OutboxRelay::new(adapter, spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 1);

    // 2. Targeted claim via wire codec acquires lease and returns verified manifest.
    let lease_1 = Uuid::new_v4();
    let claim_input = DrivePacketClaimInput {
        request_id: "req-claim-1".into(),
        worker_id: "mac-mini-0".into(),
        lease_token: lease_1,
        lease_ttl_secs: 120,
        target_correlation_id: Some(accepted.correlation_id),
        idempotency_key: "claim-main-1".into(),
    };
    let claim_wire = encode_claim_request(&claim_input);
    let decoded_claim = decode(DrivePacketRoute::Claim, "req-claim-1", &claim_wire).unwrap();
    let claim_outcome = svc
        .dispatch_route(DrivePacketRoute::Claim, "req-claim-1", decoded_claim)
        .unwrap();
    let (status_code, claim_resp_json) = dispatch_response(&claim_outcome);
    assert_eq!(status_code, 200);
    let DrivePacketClaimDisposition::Acquired(job) =
        decode_claim_response(&claim_resp_json).unwrap()
    else {
        panic!("expected Acquired claim disposition");
    };
    assert_eq!(job.correlation_id, accepted.correlation_id);
    assert_eq!(job.version, 2);
    assert_eq!(job.last_seq, 2);
    assert_eq!(job.manifest.packet_kind, DrivePacketKind::PullRequest);
    assert_eq!(job.manifest.target_branch.as_deref(), Some("main"));

    // Competing worker while lease is active sees ActiveElsewhere without stealing lease.
    let competing = svc
        .claim(DrivePacketClaimInput {
            request_id: "req-claim-2".into(),
            worker_id: "mac-mini-1".into(),
            lease_token: Uuid::new_v4(),
            lease_ttl_secs: 120,
            target_correlation_id: Some(accepted.correlation_id),
            idempotency_key: "claim-main-competing".into(),
        })
        .unwrap();
    assert_eq!(
        competing,
        DrivePacketClaimDisposition::ActiveElsewhere {
            correlation_id: accepted.correlation_id
        }
    );

    // Invariant guard: pushing `main` with `main_updated: false` is rejected at validation.
    let bad_settle = DrivePacketSettleInput {
        request_id: "req-bad-settle".into(),
        worker_id: "mac-mini-0".into(),
        correlation_id: job.correlation_id,
        lease_token: job.lease_token,
        expected_version: job.version,
        expected_last_seq: job.last_seq,
        idempotency_key: "settle-bad".into(),
        outcome: DrivePacketSettleOutcome::Succeeded {
            final_stage: "drive.pull_request_pushed".into(),
            verified_file_name: "slice-b.patch".into(),
            verified_sha256: "d".repeat(64),
            pushed_branch: Some("main".into()),
            result_revision: Some("f".repeat(40)),
            main_updated: false,
            summary: "Pushed main".into(),
            steps: vec![],
        },
    };
    assert!(bad_settle.normalize_and_validate().is_err());

    // 3. Valid settlement on `main` commits Succeeded + receipt blob + FORGE_WORKSPACES wakeup.
    let new_main_rev = "9b74c9897bac770ffc029102a200c5de88aa1122";
    let settle_input = DrivePacketSettleInput {
        request_id: "req-settle-1".into(),
        worker_id: "mac-mini-0".into(),
        correlation_id: job.correlation_id,
        lease_token: job.lease_token,
        expected_version: job.version,
        expected_last_seq: job.last_seq,
        idempotency_key: "settle-main-1".into(),
        outcome: DrivePacketSettleOutcome::Succeeded {
            final_stage: "drive.pull_request_pushed".into(),
            verified_file_name: "slice-b.patch".into(),
            verified_sha256: "d".repeat(64),
            pushed_branch: Some("main".into()),
            result_revision: Some(new_main_rev.into()),
            main_updated: true,
            summary: "Applied verified patch and pushed fast-forward update to main".into(),
            steps: vec![
                DrivePacketStepLog {
                    step_name: "verify_packet_sha256".into(),
                    exit_code: 0,
                    summary: "Verified SHA-256 of slice-b.patch on Google Drive mount".into(),
                },
                DrivePacketStepLog {
                    step_name: "git_push".into(),
                    exit_code: 0,
                    summary: "Pushed HEAD:refs/heads/main to origin".into(),
                },
            ],
        },
    };
    let settle_wire = encode_settle_request(&settle_input);
    let decoded_settle = decode(DrivePacketRoute::Settle, "req-settle-1", &settle_wire).unwrap();
    let settle_outcome = svc
        .dispatch_route(DrivePacketRoute::Settle, "req-settle-1", decoded_settle)
        .unwrap();
    let (settle_code, settle_resp_json) = dispatch_response(&settle_outcome);
    assert_eq!(settle_code, 200);
    let settled = decode_settled_response(&settle_resp_json).unwrap();
    assert_eq!(settled.status, "succeeded");
    assert_eq!(settled.sequence, 3);
    assert_eq!(settled.result_revision.as_deref(), Some(new_main_rev));
    assert!(settled.main_updated);
    assert!(settled.workspace_wake_enqueued);
    assert!(!settled.replayed);

    // Receipt artifact is content-addressed and stored in forge_kernel.artifacts.
    let KernelStoreResponse::ArtifactLoaded(Some(receipt_blob)) = external_store
        .execute(KernelStoreRequest::LoadArtifact {
            sha256: settled.receipt_sha256.clone(),
        })
        .unwrap()
    else {
        panic!("expected stored execution receipt artifact");
    };
    assert_eq!(receipt_blob.media_type, DRIVE_PACKET_RECEIPT_MEDIA_TYPE);

    // Exact settlement replay returns replayed=true without writing a second wakeup.
    let mut replay_input = settle_input.clone();
    replay_input.request_id = "req-settle-replay".into();
    let replayed = svc.settle(replay_input).unwrap();
    assert!(replayed.replayed);
    assert_eq!(replayed.sub_event_id, settled.sub_event_id);

    // Duplicate redelivered claim after completion observes AlreadyTerminal("succeeded").
    let late_claim = svc
        .claim(DrivePacketClaimInput {
            request_id: "req-claim-late".into(),
            worker_id: "mac-mini-0".into(),
            lease_token: Uuid::new_v4(),
            lease_ttl_secs: 120,
            target_correlation_id: Some(accepted.correlation_id),
            idempotency_key: "claim-late".into(),
        })
        .unwrap();
    assert_eq!(
        late_claim,
        DrivePacketClaimDisposition::AlreadyTerminal {
            correlation_id: accepted.correlation_id,
            status: "succeeded".into(),
        }
    );

    // Relay drains the atomic FORGE_WORKSPACES (`forge.workspaces.wake`) return event!
    assert_eq!(relay.run_once(16).unwrap(), 1);
    let events = spy.0.lock().unwrap().clone();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].event_id, settled.sub_event_id);
    assert_eq!(events[1].stream(), WORKSPACE_STREAM);
    assert_eq!(events[1].subject(), WORKSPACE_SUBJECT);
    assert_eq!(
        events[1].kind,
        DeliveryKind::WorkspaceWake {
            project: "homelab".into(),
        }
    );
}

#[test]
fn non_main_branch_and_failed_settlements_do_not_emit_workspace_wake() {
    let now_ms = Arc::new(Mutex::new(1_796_930_000_000i64));
    let (svc, external_store, relay_store) = fixture(Arc::clone(&now_ms));
    let adapter = KernelOutboxAdapter::new(relay_store);
    let spy = MultiStreamSpyPublisher::default();
    let relay = OutboxRelay::new(adapter, spy.clone());

    // Feature branch candidate_test -> Succeeded with zero workspace_wake outbox rows.
    let cmd = decode(
        DrivePacketRoute::Notify,
        "req-feat",
        &notify_body(
            "req-feat",
            "idem-feat-1",
            "candidate_test",
            Some("rc/slice-b-smoke"),
        ),
    )
    .unwrap();
    let accepted = svc
        .dispatch(DrivePacketRoute::Notify, "req-feat", cmd)
        .unwrap();
    assert_eq!(relay.run_once(16).unwrap(), 1);

    let DrivePacketClaimDisposition::Acquired(job) = svc
        .claim(DrivePacketClaimInput {
            request_id: "req-claim-next".into(),
            worker_id: "mac-mini-0".into(),
            lease_token: Uuid::new_v4(),
            lease_ttl_secs: 60,
            target_correlation_id: None,
            idempotency_key: "claim-next-1".into(),
        })
        .unwrap()
    else {
        panic!("expected ClaimNext to acquire queued feature job");
    };
    assert_eq!(job.correlation_id, accepted.correlation_id);

    let settled = svc
        .settle(DrivePacketSettleInput {
            request_id: "req-settle-feat".into(),
            worker_id: "mac-mini-0".into(),
            correlation_id: job.correlation_id,
            lease_token: job.lease_token,
            expected_version: job.version,
            expected_last_seq: job.last_seq,
            idempotency_key: "settle-feat-1".into(),
            outcome: DrivePacketSettleOutcome::Failed {
                final_stage: "drive.candidate_test".into(),
                error_code: "candidate_verification_failed".into(),
                detail: "cargo test failed with exit code 101".into(),
                steps: vec![DrivePacketStepLog {
                    step_name: "candidate_verify".into(),
                    exit_code: 101,
                    summary: "1 test failed in suite".into(),
                }],
            },
        })
        .unwrap();
    assert_eq!(settled.status, "failed");
    assert!(!settled.main_updated);
    assert!(!settled.workspace_wake_enqueued);
    assert_eq!(relay.run_once(16).unwrap(), 0);

    let KernelStoreResponse::Timeline { head, .. } = external_store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: accepted.correlation_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected timeline");
    };
    assert_eq!(head.status, OrchestrationStatus::Failed);

    // Wrong lease token on an already terminal orchestration conflicts cleanly.
    let conflict = svc.settle(DrivePacketSettleInput {
        request_id: "req-conflict".into(),
        worker_id: "mac-mini-0".into(),
        correlation_id: job.correlation_id,
        lease_token: Uuid::new_v4(),
        expected_version: job.version,
        expected_last_seq: job.last_seq,
        idempotency_key: "settle-different-key".into(),
        outcome: DrivePacketSettleOutcome::Failed {
            final_stage: "drive.candidate_test".into(),
            error_code: "duplicate".into(),
            detail: "should conflict".into(),
            steps: vec![],
        },
    });
    assert!(matches!(
        conflict,
        Err(DrivePacketError::Rejected { status: 409, .. })
    ));
}
