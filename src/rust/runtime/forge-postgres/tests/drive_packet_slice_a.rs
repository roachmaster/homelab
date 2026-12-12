//! End-to-end PostgreSQL 16 integration tests for Slice A Drive packet single-transaction
//! persistence (`PgKernelStore`), idempotent replay, conflict rejection, and `PgKernelOutbox`
//! relay publication + pruning under `0083`/`0084` RLS and role ACLs.

#![cfg(feature = "test-support")]

use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::runner_composition::create_drive_packet_service;
use forge_postgres::{PgConfig, PgKernelOutbox};
use forge_work::drive_packet::{
    decode, DrivePacketDispatchPort, DrivePacketError, DrivePacketKind, DrivePacketManifest,
    DrivePacketRoute, DRIVE_PACKET_MEDIA_TYPE, MAC_DRIVE_INGEST_PROFILE, MAC_DRIVE_INGEST_QUEUE,
    MAC_DRIVE_INGEST_SUBJECT,
};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, TASK_STREAM,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

fn work_config() -> forge_work::work_config::WorkApiConfig {
    forge_work::work_config::parse_work_config(&json!({
        "owner": "mission-control",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "grok-primary": {
                "backend": "grok",
                "model": "fixture",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/grok",
                "execution_enabled": true
            },
            "codex-primary": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10"
            }
        },
        "project_workflows": {
            "homelab": {
                "author_profile": "grok-primary",
                "reviewer_profile": "codex-primary"
            }
        },
        "workflow_policy_compatibility": "forge-frozen-workflow-roles-v1"
    }))
    .unwrap()
}

fn candidate_packet_body(request_id: &str, idem: &str) -> Value {
    json!({
        "kind": "drive_packet_notify",
        "request_id": request_id,
        "project_alias": "homelab",
        "packet_kind": "candidate_test",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-a",
        "drive_folder_id": "12RjFoRl7-n7Y_uKE__Z2RvSpaE7TJB62",
        "patch_file_name": "forge-drive-packet-automation-slice-a.patch",
        "bundle_file_name": "forge-drive-packet-automation-slice-a-bundle.zip",
        "manifest_file_name": "IMPLEMENTATION_MANIFEST",
        "packet_sha256": "4".repeat(64),
        "base_revision": "ee58a1399edcca5fe5e2625ec973c2f9cab648a4",
        "target_branch": "rc/drive-packet-slice-a",
        "summary": "Run RC candidate smoke tests on Slice A Drive packet",
        "idempotency_key": idem,
    })
}

#[derive(Clone, Default)]
struct SpyPublisher(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for SpyPublisher {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: Self::Request) -> Result<Self::Response, Self::Error> {
        let mut guard = self.0.lock().unwrap();
        guard.push(event);
        Ok(PublishReceipt {
            stream: TASK_STREAM.to_string(),
            sequence: u64::try_from(guard.len()).unwrap(),
        })
    }
}

#[test]
fn drive_packet_slice_a_commits_single_transaction_replays_cleanly_and_relays_outbox_on_pg16() {
    if !pg16_available() {
        return;
    }
    let cluster = DisposablePostgresCluster::start().unwrap();
    cluster
        .enroll_kernel_principals("mission-control", "homelab")
        .unwrap();
    let cfg = work_config();
    let agent_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_agent".into(),
        ..PgConfig::new("mission-control")
    };
    let relay_pg = PgConfig {
        host: cluster.root.display().to_string(),
        user: "forge_event_relay".into(),
        ..PgConfig::new("mission-control")
    };

    let service = create_drive_packet_service(&cfg, &agent_pg).unwrap();
    let cmd = decode(
        DrivePacketRoute::Notify,
        "req-pg-1",
        &candidate_packet_body("req-pg-1", "idem-pg-slice-a"),
    )
    .unwrap();
    let accepted = service
        .dispatch(DrivePacketRoute::Notify, "req-pg-1", cmd)
        .unwrap();
    assert!(!accepted.replayed);
    assert_eq!(accepted.packet_kind, DrivePacketKind::CandidateTest);
    assert_eq!(accepted.current_stage, "drive.candidate_test");
    assert_eq!(accepted.assigned_queue, MAC_DRIVE_INGEST_QUEUE);
    assert_eq!(accepted.sequence, 1);

    // Exact replay commits zero additional rows.
    let replay_cmd = decode(
        DrivePacketRoute::Notify,
        "req-pg-2",
        &candidate_packet_body("req-pg-2", "idem-pg-slice-a"),
    )
    .unwrap();
    let replayed = service
        .dispatch(DrivePacketRoute::Notify, "req-pg-2", replay_cmd)
        .unwrap();
    assert!(replayed.replayed);
    assert_eq!(replayed.correlation_id, accepted.correlation_id);
    assert_eq!(replayed.sub_event_id, accepted.sub_event_id);

    // Conflicting replay under same idempotency_key rejects with 409 Conflict.
    let mut mutated = candidate_packet_body("req-pg-3", "idem-pg-slice-a");
    mutated["target_branch"] = json!("rc/different-branch");
    let conflict_cmd = decode(DrivePacketRoute::Notify, "req-pg-3", &mutated).unwrap();
    let err = service
        .dispatch(DrivePacketRoute::Notify, "req-pg-3", conflict_cmd)
        .unwrap_err();
    assert!(matches!(
        err,
        DrivePacketError::Rejected {
            status: 409,
            code: "idempotency_conflict",
            ..
        }
    ));

    // Verify exact row counts and artifact body directly in PostgreSQL 16.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let head_rows = admin
            .query(
                "SELECT lifecycle_kind, visibility_boundary, current_stage, status, \
                        assigned_queue, version, last_seq \
                   FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                &[&accepted.correlation_id],
            )
            .await
            .unwrap();
        assert_eq!(head_rows.len(), 1);
        assert_eq!(head_rows[0].get::<_, String>(0), "release_promotion");
        assert_eq!(head_rows[0].get::<_, String>(1), "external");
        assert_eq!(head_rows[0].get::<_, String>(2), "drive.candidate_test");
        assert_eq!(head_rows[0].get::<_, String>(3), "queued");
        assert_eq!(
            head_rows[0].get::<_, Option<String>>(4).as_deref(),
            Some(MAC_DRIVE_INGEST_QUEUE)
        );
        assert_eq!(head_rows[0].get::<_, i64>(5), 1);
        assert_eq!(head_rows[0].get::<_, i64>(6), 1);

        let ev_count: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_kernel.sub_events WHERE correlation_id = $1",
                &[&accepted.correlation_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(ev_count, 1);

        let art_row = admin
            .query_one(
                "SELECT media_type, body FROM forge_kernel.artifacts WHERE sha256 = $1",
                &[&accepted.manifest_sha256],
            )
            .await
            .unwrap();
        assert_eq!(art_row.get::<_, String>(0), DRIVE_PACKET_MEDIA_TYPE);
        let raw_body: Vec<u8> = art_row.get(1);
        let decoded = DrivePacketManifest::from_json_bytes(&raw_body).unwrap();
        assert_eq!(
            decoded.target_branch.as_deref(),
            Some("rc/drive-packet-slice-a")
        );

        let outbox_count: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_kernel.outbox \
                 WHERE correlation_id = $1 AND confirmed_at IS NULL",
                &[&accepted.correlation_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(outbox_count, 1);
    });

    // Relay and prune outbox row as least-privilege `forge_event_relay` role under 0084 RLS.
    let spy = SpyPublisher::default();
    let relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.run_once(16).unwrap(), 0);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 1);

    let published = spy.0.lock().unwrap();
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

    rt.block_on(async {
        let admin = cluster.connect("postgres").await.unwrap();
        let remaining: i64 = admin
            .query_one(
                "SELECT count(*) FROM forge_kernel.outbox WHERE correlation_id = $1",
                &[&accepted.correlation_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(remaining, 0);
    });
}
