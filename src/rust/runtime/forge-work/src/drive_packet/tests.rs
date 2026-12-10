//! Offline unit tests for Drive packet validation, single-transaction kernel admission,
//! idempotent replay, conflict rejection, and landed `KernelOutboxAdapter` relay delivery.

use super::{
    accepted_response, decode, destination, failed, handles, DrivePacketDispatchPort,
    DrivePacketError, DrivePacketKind, DrivePacketManifest, DrivePacketRoute, DrivePacketService,
    KernelOutboxAdapter, DRIVE_PACKET_MEDIA_TYPE, DRIVE_PACKET_NOTIFY_DESTINATION,
    MAC_DRIVE_INGEST_PROFILE, MAC_DRIVE_INGEST_QUEUE, MAC_DRIVE_INGEST_SUBJECT,
};
use crate::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, TASK_STREAM,
};
use crate::kernel::{
    KernelStoreRequest, KernelStoreResponse, LifecycleKind, MemoryKernelStore, OrchestrationStatus,
    VisibilityBoundary,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

fn fixture_service() -> (
    DrivePacketService<MemoryKernelStore>,
    MemoryKernelStore,
    MemoryKernelStore,
) {
    let external_store = MemoryKernelStore::new("mission-control", VisibilityBoundary::External);
    let internal_relay_store = external_store.with_boundary(VisibilityBoundary::Internal);
    let allowed = BTreeSet::from(["homelab".to_string()]);
    let svc = DrivePacketService::with_clock(
        "mission-control",
        allowed,
        external_store.clone(),
        Arc::new(|| 1_796_900_000_000),
    )
    .unwrap();
    (svc, external_store, internal_relay_store)
}

fn pr_body(request_id: &str, idem: &str) -> Value {
    json!({
        "kind": "drive_packet_notify",
        "request_id": request_id,
        "project_alias": "homelab",
        "packet_kind": "pull_request",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-a",
        "drive_folder_id": "12RjFoRl7-n7Y_uKE__Z2RvSpaE7TJB62",
        "patch_file_name": "forge-drive-packet-slice-a.patch",
        "bundle_file_name": "forge-drive-packet-slice-a-bundle.zip",
        "manifest_file_name": "IMPLEMENTATION_MANIFEST",
        "packet_sha256": "A".repeat(64),
        "base_revision": "E".repeat(40),
        "target_branch": "feat/drive-packet-slice-a",
        "summary": "Stage Slice A drive packet ingress and outbox persistence",
        "idempotency_key": idem,
    })
}

#[derive(Clone, Default)]
struct SpyPublisher {
    fail_next: Arc<Mutex<bool>>,
    published: Arc<Mutex<Vec<DeliveryEvent>>>,
}

impl IoClient for SpyPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut fail_guard = self.fail_next.lock().unwrap();
        if *fail_guard {
            *fail_guard = false;
            return Err(DeliveryError::Publisher(
                "transient broker disconnect".into(),
            ));
        }
        let mut guard = self.published.lock().unwrap();
        guard.push(event);
        Ok(PublishReceipt {
            stream: TASK_STREAM.to_string(),
            sequence: u64::try_from(guard.len()).unwrap(),
        })
    }
}

#[test]
fn route_codec_enforces_destination_header_agreement_and_packet_invariants() {
    assert!(handles(DRIVE_PACKET_NOTIFY_DESTINATION));
    assert!(!handles("ide.work.submit"));
    assert_eq!(
        destination(DRIVE_PACKET_NOTIFY_DESTINATION).unwrap(),
        DrivePacketRoute::Notify
    );
    assert!(destination("drive.unknown").is_err());

    // Variant / request_id / unknown-field checks before any business effect.
    let mut wrong_kind = pr_body("req-1", "idem-1");
    wrong_kind["kind"] = json!("work_submit");
    assert!(decode(DrivePacketRoute::Notify, "req-1", &wrong_kind).is_err());

    let mismatched_id = pr_body("req-1", "idem-1");
    assert!(decode(DrivePacketRoute::Notify, "req-2", &mismatched_id).is_err());

    let mut extra_key = pr_body("req-1", "idem-1");
    extra_key["unexpected"] = json!(true);
    assert!(decode(DrivePacketRoute::Notify, "req-1", &extra_key).is_err());

    // Traversal, absolute path, unsafe branch, and missing code-packet targets reject cleanly.
    for bad_path in ["/abs/path", "ide/../escape", "ide/sub/", "ide\\win", ""] {
        let mut body = pr_body("req-1", "idem-1");
        body["drive_folder_path"] = json!(bad_path);
        assert!(decode(DrivePacketRoute::Notify, "req-1", &body).is_err());
    }
    for bad_branch in [
        "",
        "/main",
        "feat..bad",
        "feat@{0}",
        "feat/branch.lock",
        "-dash",
    ] {
        let mut body = pr_body("req-1", "idem-1");
        body["target_branch"] = json!(bad_branch);
        assert!(decode(DrivePacketRoute::Notify, "req-1", &body).is_err());
    }
    let mut missing_rev = pr_body("req-1", "idem-1");
    missing_rev["base_revision"] = Value::Null;
    assert!(decode(DrivePacketRoute::Notify, "req-1", &missing_rev).is_err());

    // Plan packets do not require base_revision, target_branch, or patch/bundle files.
    let plan = json!({
        "kind": "drive_packet_notify",
        "request_id": "req-plan",
        "project_alias": "homelab",
        "packet_kind": "plan",
        "drive_folder_path": "ide/homelab-slice-a-plan",
        "manifest_file_name": "PLAN_MANIFEST",
        "packet_sha256": "b".repeat(64),
        "summary": "Review architectural plan for Mac mini drive ingestion",
        "idempotency_key": "plan-key-1",
    });
    assert!(decode(DrivePacketRoute::Notify, "req-plan", &plan).is_ok());
}

#[test]
fn service_commits_orchestration_artifact_and_outbox_atomically_with_replay_and_relay() {
    let (svc, external_store, relay_store) = fixture_service();

    // Disallowed project rejects with 403 and writes nothing.
    let mut denied_body = pr_body("req-denied", "idem-denied");
    denied_body["project_alias"] = json!("other-repo");
    let denied_cmd = decode(DrivePacketRoute::Notify, "req-denied", &denied_body).unwrap();
    let denied_err = svc
        .dispatch(DrivePacketRoute::Notify, "req-denied", denied_cmd)
        .unwrap_err();
    let (status, payload) = failed(Some("req-denied"), &denied_err);
    assert_eq!(status, 403);
    assert_eq!(payload["event"]["code"], "project_not_allowed");

    // Valid PullRequest packet commits orchestration head, seq=1 event, manifest blob, and outbox.
    let body = pr_body("req-100", "idem-slice-a");
    let cmd = decode(DrivePacketRoute::Notify, "req-100", &body).unwrap();
    let accepted = svc
        .dispatch(DrivePacketRoute::Notify, "req-100", cmd)
        .unwrap();
    assert!(!accepted.replayed);
    assert_eq!(accepted.packet_kind, DrivePacketKind::PullRequest);
    assert_eq!(accepted.current_stage, "drive.pull_request");
    assert_eq!(accepted.assigned_queue, MAC_DRIVE_INGEST_QUEUE);
    assert_eq!(accepted.sequence, 1);
    let (code, envelope) = accepted_response(&accepted);
    assert_eq!(code, 202);
    assert_eq!(envelope["event"]["kind"], "drive_packet_notified");

    // Inspect persisted timeline & artifact in the store.
    let KernelStoreResponse::Timeline { head, events } = external_store
        .execute(KernelStoreRequest::LoadTimeline {
            correlation_id: accepted.correlation_id,
            after_seq: 0,
        })
        .unwrap()
    else {
        panic!("expected timeline");
    };
    assert_eq!(head.lifecycle_kind, LifecycleKind::ReleasePromotion);
    assert_eq!(head.visibility_boundary, VisibilityBoundary::External);
    assert_eq!(head.status, OrchestrationStatus::Queued);
    assert_eq!(head.assigned_queue.as_deref(), Some(MAC_DRIVE_INGEST_QUEUE));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].node_name, "drive.packet_notified");
    assert_eq!(
        events[0].artifact_sha256.as_deref(),
        Some(accepted.manifest_sha256.as_str())
    );

    let KernelStoreResponse::ArtifactLoaded(Some(blob)) = external_store
        .execute(KernelStoreRequest::LoadArtifact {
            sha256: accepted.manifest_sha256.clone(),
        })
        .unwrap()
    else {
        panic!("expected stored manifest artifact");
    };
    assert_eq!(blob.media_type, DRIVE_PACKET_MEDIA_TYPE);
    let manifest = DrivePacketManifest::from_json_bytes(&blob.body).unwrap();
    assert_eq!(manifest.packet_sha256, "a".repeat(64));
    assert_eq!(
        manifest.base_revision.as_deref(),
        Some("e".repeat(40).as_str())
    );
    assert_eq!(
        manifest.target_branch.as_deref(),
        Some("feat/drive-packet-slice-a")
    );

    // Exact retry with the same idempotency_key replays without duplicating events or outbox rows.
    let retry_cmd = decode(
        DrivePacketRoute::Notify,
        "req-101",
        &pr_body("req-101", "idem-slice-a"),
    )
    .unwrap();
    let replayed = svc
        .dispatch(DrivePacketRoute::Notify, "req-101", retry_cmd)
        .unwrap();
    assert!(replayed.replayed);
    assert_eq!(replayed.correlation_id, accepted.correlation_id);
    assert_eq!(replayed.sub_event_id, accepted.sub_event_id);
    assert_eq!(replayed.manifest_sha256, accepted.manifest_sha256);

    // Same idempotency_key with mutated packet_sha256 rejects with 409 Conflict.
    let mut conflicting = pr_body("req-102", "idem-slice-a");
    conflicting["packet_sha256"] = json!("c".repeat(64));
    let conflict_cmd = decode(DrivePacketRoute::Notify, "req-102", &conflicting).unwrap();
    let conflict_err = svc
        .dispatch(DrivePacketRoute::Notify, "req-102", conflict_cmd)
        .unwrap_err();
    assert!(matches!(
        conflict_err,
        DrivePacketError::Rejected {
            status: 409,
            code: "idempotency_conflict",
            ..
        }
    ));

    // Relay outbox through KernelOutboxAdapter + OutboxRelay, including transient broker failure.
    let now = Arc::new(Mutex::new(1_796_900_005_000i64));
    let clock_now = Arc::clone(&now);
    let outbox_adapter = KernelOutboxAdapter::with_session_and_clock(
        relay_store,
        Uuid::new_v4(),
        30,
        Arc::new(move || *clock_now.lock().unwrap()),
    );
    let spy = SpyPublisher {
        fail_next: Arc::new(Mutex::new(true)),
        published: Arc::new(Mutex::new(Vec::new())),
    };
    let relay = OutboxRelay::new(outbox_adapter, spy.clone());
    assert!(matches!(
        relay.run_once(16),
        Err(DeliveryError::Publisher(_))
    ));
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 1);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 0);

    let published = spy.published.lock().unwrap().clone();
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].event_id, accepted.sub_event_id);
    assert_eq!(published[0].subject(), MAC_DRIVE_INGEST_SUBJECT);
    assert_eq!(
        published[0].kind,
        DeliveryKind::TaskDispatch {
            task_id: accepted.correlation_id,
            profile: MAC_DRIVE_INGEST_PROFILE.to_string(),
        }
    );
}
