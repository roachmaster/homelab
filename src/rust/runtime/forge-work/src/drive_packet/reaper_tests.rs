//! Offline unit tests for the bounded, idempotent `drive_packet` expired-lease reaper.

use super::{
    decode, DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketDispatchPort,
    DrivePacketError, DrivePacketReapDisposition, DrivePacketRoute, DrivePacketService,
    DrivePacketSettleInput, DrivePacketSettleOutcome, KernelOutboxAdapter,
    MAC_DRIVE_INGEST_PROFILE, MAC_DRIVE_INGEST_QUEUE, MAX_REAP_LIMIT,
};
use crate::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt,
};
use crate::kernel::{
    KernelStoreRequest, KernelStoreResponse, MemoryKernelStore, OrchestrationStatus,
    SubEventPayload, VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Clone, Default)]
struct SpyPublisher(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for SpyPublisher {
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

fn notify_packet(svc: &DrivePacketService<MemoryKernelStore>, req_id: &str, idem: &str) -> Uuid {
    let body: Value = json!({
        "kind": "drive_packet_notify",
        "request_id": req_id,
        "project_alias": "homelab",
        "packet_kind": "pull_request",
        "drive_folder_path": "ide/reaper-test",
        "patch_file_name": "fix.patch",
        "packet_sha256": "a".repeat(64),
        "base_revision": "b".repeat(40),
        "target_branch": "main",
        "summary": format!("Reaper test packet {idem}"),
        "idempotency_key": idem,
    });
    let cmd = decode(DrivePacketRoute::Notify, req_id, &body).unwrap();
    svc.dispatch(DrivePacketRoute::Notify, req_id, cmd)
        .unwrap()
        .correlation_id
}

#[test]
fn expired_lease_is_reaped_to_queued_idempotently_and_becomes_reclaimable() {
    let now_ms = Arc::new(Mutex::new(1_800_000_000_000i64));
    let (svc, external_store, relay_store) = fixture(Arc::clone(&now_ms));

    let id = notify_packet(&svc, "req-n1", "idem-reap-1");

    // Drain initial notify dispatch wakeup so we can assert the reap wakeup independently.
    let relay_spy = SpyPublisher::default();
    let relay = OutboxRelay::new(KernelOutboxAdapter::new(relay_store), relay_spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);

    // Worker 1 claims with 60s lease TTL and disappears without settling.
    let stale_token = Uuid::new_v4();
    let DrivePacketClaimDisposition::Acquired(job) = svc
        .claim(DrivePacketClaimInput {
            request_id: "req-c1".into(),
            worker_id: "mac-mini-0".into(),
            lease_token: stale_token,
            lease_ttl_secs: 60,
            target_correlation_id: Some(id),
            idempotency_key: "claim-reap-1".into(),
        })
        .unwrap()
    else {
        panic!("expected acquired lease");
    };
    assert_eq!(job.correlation_id, id);

    // Advance past lease expiry (+61s).
    *now_ms.lock().unwrap() += 61_000;

    // First reap pass returns the expired lease to Queued via existing StageQueued event.
    let report1 = svc.reap_tracked_expired_leases(16).unwrap();
    assert_eq!(report1.inspected, 1);
    assert_eq!(report1.reaped, vec![id]);
    assert_eq!(report1.skipped_live, 0);
    assert_eq!(report1.skipped_not_leased, 0);
    assert_eq!(report1.skipped_conflict, 0);

    // Verify kernel head is Queued with cleared lease fields and existing StageQueued event kind.
    let KernelStoreResponse::Timeline { head, events } = external_store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected timeline");
    };
    assert_eq!(head.status, OrchestrationStatus::Queued);
    assert_eq!(head.assigned_queue.as_deref(), Some(MAC_DRIVE_INGEST_QUEUE));
    assert_eq!(head.lease_holder, None);
    assert_eq!(head.lease_token, None);
    assert_eq!(head.lease_expires_at_ms, None);
    assert_eq!(head.last_seq, 3);
    assert!(matches!(
        events.last().unwrap().payload,
        SubEventPayload::StageQueued { ref queue, .. } if queue == MAC_DRIVE_INGEST_QUEUE
    ));

    // Reap emitted a TaskDispatch wakeup so JetStream workers re-claim promptly.
    assert_eq!(relay.run_once(16).unwrap(), 1);
    let published = relay_spy.0.lock().unwrap().clone();
    assert_eq!(published.len(), 2);
    assert_eq!(
        published[1].kind,
        DeliveryKind::TaskDispatch {
            task_id: id,
            profile: MAC_DRIVE_INGEST_PROFILE.into(),
        }
    );

    // Second reap pass (both tracked and explicit candidate list) is a complete idempotent no-op.
    let report2 = svc.reap_tracked_expired_leases(16).unwrap();
    assert_eq!(report2.inspected, 0);
    assert!(report2.reaped.is_empty());

    let report3 = svc.reap_expired_leases(&[id, id], 16).unwrap();
    assert_eq!(report3.inspected, 1);
    assert!(report3.reaped.is_empty());
    assert_eq!(report3.skipped_not_leased, 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);

    // Stale worker attempting to settle with the expired lease token is fenced out (409 Conflict).
    let stale_settle = svc.settle(DrivePacketSettleInput {
        request_id: "req-stale-settle".into(),
        worker_id: "mac-mini-0".into(),
        correlation_id: id,
        lease_token: stale_token,
        expected_version: job.version,
        expected_last_seq: job.last_seq,
        idempotency_key: "settle-stale-1".into(),
        outcome: DrivePacketSettleOutcome::Failed {
            final_stage: "drive.pull_request".into(),
            error_code: "stale".into(),
            detail: "should be rejected".into(),
            steps: vec![],
        },
    });
    assert!(matches!(
        stale_settle,
        Err(DrivePacketError::Rejected { status: 409, .. })
    ));

    // A healthy worker now re-claims the returned orchestration cleanly.
    let new_token = Uuid::new_v4();
    let DrivePacketClaimDisposition::Acquired(reclaimed) = svc
        .claim(DrivePacketClaimInput {
            request_id: "req-c2".into(),
            worker_id: "mac-mini-1".into(),
            lease_token: new_token,
            lease_ttl_secs: 120,
            target_correlation_id: None,
            idempotency_key: "claim-reap-2".into(),
        })
        .unwrap()
    else {
        panic!("expected reclaimed job after reap");
    };
    assert_eq!(reclaimed.correlation_id, id);
    assert_eq!(reclaimed.lease_token, new_token);
}

#[test]
fn live_unexpired_lease_is_never_reaped() {
    let now_ms = Arc::new(Mutex::new(1_800_100_000_000i64));
    let (svc, external_store, _) = fixture(Arc::clone(&now_ms));

    let id = notify_packet(&svc, "req-live", "idem-live-1");
    let token = Uuid::new_v4();
    let DrivePacketClaimDisposition::Acquired(job) = svc
        .claim(DrivePacketClaimInput {
            request_id: "req-claim-live".into(),
            worker_id: "mac-mini-0".into(),
            lease_token: token,
            lease_ttl_secs: 120,
            target_correlation_id: Some(id),
            idempotency_key: "claim-live-1".into(),
        })
        .unwrap()
    else {
        panic!("expected acquired lease");
    };

    // Advance 119s (1s before expiry): lease is still live and must NOT be reaped.
    *now_ms.lock().unwrap() += 119_000;
    assert_eq!(
        svc.reap_expired_lease(id).unwrap(),
        DrivePacketReapDisposition::Live
    );
    let report = svc.reap_tracked_expired_leases(16).unwrap();
    assert_eq!(report.inspected, 1);
    assert!(report.reaped.is_empty());
    assert_eq!(report.skipped_live, 1);

    // Kernel head remains Leased with original holder, token, and version.
    let KernelStoreResponse::Timeline { head, .. } = external_store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected timeline");
    };
    assert_eq!(head.status, OrchestrationStatus::Leased);
    assert_eq!(head.lease_token, Some(token));
    assert_eq!(head.version, job.version);
}

#[test]
fn reap_is_strictly_bounded_and_rejects_invalid_limits() {
    let now_ms = Arc::new(Mutex::new(1_800_200_000_000i64));
    let (svc, _, _) = fixture(Arc::clone(&now_ms));

    assert!(svc.reap_expired_leases(&[], 0).is_err());
    assert!(svc.reap_expired_leases(&[], MAX_REAP_LIMIT + 1).is_err());
    assert!(svc.reap_expired_lease(Uuid::nil()).is_err());

    let id1 = notify_packet(&svc, "req-b1", "idem-b1");
    let id2 = notify_packet(&svc, "req-b2", "idem-b2");
    let id3 = notify_packet(&svc, "req-b3", "idem-b3");

    for (idx, id) in [id1, id2, id3].into_iter().enumerate() {
        let _ = svc
            .claim(DrivePacketClaimInput {
                request_id: format!("req-bc-{idx}"),
                worker_id: "mac-mini-0".into(),
                lease_token: Uuid::new_v4(),
                lease_ttl_secs: 30,
                target_correlation_id: Some(id),
                idempotency_key: format!("claim-b-{idx}"),
            })
            .unwrap();
    }

    *now_ms.lock().unwrap() += 31_000;

    // Bound of 2 reaps exactly 2 out of 3 expired leases; next pass reaps the remaining 1.
    let pass1 = svc.reap_tracked_expired_leases(2).unwrap();
    assert_eq!(pass1.reaped.len(), 2);
    let pass2 = svc.reap_tracked_expired_leases(2).unwrap();
    assert_eq!(pass2.reaped.len(), 1);
    let pass3 = svc.reap_tracked_expired_leases(2).unwrap();
    assert!(pass3.reaped.is_empty());
    assert_eq!(pass3.inspected, 0);
}
