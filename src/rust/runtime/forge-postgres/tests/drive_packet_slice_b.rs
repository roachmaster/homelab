//! End-to-end PostgreSQL 16 integration test for Slice B:
//! `drive.packet.notify` (`PgKernelStore::Start` + `PgKernelOutbox` `FORGE_TASKS` relay) ->
//! Mac mini `drive.packet.claim` -> `DrivePacketPodExecutor` (`Plan`, `CandidateTest`, and
//! `PullRequest` to `main`) -> `drive.packet.settle` -> atomic `PgKernelOutbox` `FORGE_WORKSPACES`
//! (`forge.workspaces.wake`) return event publication under `0083`/`0084` RLS and role ACLs.

#![cfg(feature = "test-support")]

use forge_clients::fs::{FsService, MemoryFsClient};
use forge_core::io_client::IoClient;
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_postgres::runner_composition::create_drive_packet_service;
use forge_postgres::{PgConfig, PgKernelOutbox};
use forge_work::drive_packet::{
    decode, DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketDispatchPort,
    DrivePacketRoute, DrivePacketSettleInput, MAC_DRIVE_INGEST_PROFILE, MAC_DRIVE_INGEST_SUBJECT,
};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, TASK_STREAM,
    WORKSPACE_STREAM, WORKSPACE_SUBJECT,
};
use forge_work::worker::drive_ingest::{
    DriveIngestCommandOutput, DriveIngestCommandRequest, DriveIngestExecutorConfig,
    DrivePacketPodExecutor,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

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

#[derive(Clone, Default)]
struct ScriptedProcess(Arc<Mutex<VecDeque<DriveIngestCommandOutput>>>);

impl ScriptedProcess {
    fn push_ok(&self, stdout: &str) {
        self.0.lock().unwrap().push_back(DriveIngestCommandOutput {
            exit_code: 0,
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        });
    }
}

impl IoClient for ScriptedProcess {
    type Request = DriveIngestCommandRequest;
    type Response = DriveIngestCommandOutput;
    type Error = String;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(DriveIngestCommandOutput {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            }))
    }
}

#[test]
fn drive_packet_slice_b_claims_executes_pushes_main_and_relays_workspace_wake_on_pg16() {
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
    let spy = MultiStreamSpyPublisher::default();
    let relay = OutboxRelay::new(PgKernelOutbox::new(relay_pg), spy.clone());

    // 1. Admit PullRequest packet targeting `main`.
    let patch_bytes = b"diff --git a/src/main.rs b/src/main.rs\n";
    let patch_sha = format!("{:x}", Sha256::digest(patch_bytes));
    let notify_json = json!({
        "kind": "drive_packet_notify",
        "request_id": "pg16-notify-main",
        "project_alias": "homelab",
        "packet_kind": "pull_request",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-b",
        "patch_file_name": "slice-b-main.patch",
        "manifest_file_name": "IMPLEMENTATION_MANIFEST",
        "packet_sha256": patch_sha,
        "base_revision": "ee58a1399edcca5fe5e2625ec973c2f9cab648a4",
        "target_branch": "main",
        "summary": "Promote Slice B Mac mini pod executor onto main",
        "idempotency_key": "pg16-slice-b-main-1",
    });
    let notify_cmd = decode(DrivePacketRoute::Notify, "pg16-notify-main", &notify_json).unwrap();
    let accepted = service
        .dispatch(DrivePacketRoute::Notify, "pg16-notify-main", notify_cmd)
        .unwrap();

    // 2. PgKernelOutbox drains FORGE_TASKS (`forge.tasks.dispatch.mac-drive-ingest`) wakeup.
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 1);
    {
        let events = spy.0.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].stream(), TASK_STREAM);
        assert_eq!(events[0].subject(), MAC_DRIVE_INGEST_SUBJECT);
        assert_eq!(
            events[0].kind,
            DeliveryKind::TaskDispatch {
                task_id: accepted.correlation_id,
                profile: MAC_DRIVE_INGEST_PROFILE.into(),
            }
        );
    }

    // 3. Mac mini worker claims orchestration on `PgKernelStore` via `forge_agent` role.
    let lease_token = Uuid::new_v4();
    let DrivePacketClaimDisposition::Acquired(job) = service
        .claim(DrivePacketClaimInput {
            request_id: "pg16-claim-1".into(),
            worker_id: "mac-mini-pod-0".into(),
            lease_token,
            lease_ttl_secs: 300,
            target_correlation_id: Some(accepted.correlation_id),
            idempotency_key: "pg16-claim-idem-1".into(),
        })
        .unwrap()
    else {
        panic!("expected PG16 claim to acquire orchestration lease");
    };
    assert_eq!(job.correlation_id, accepted.correlation_id);
    assert_eq!(job.version, 2);
    assert_eq!(job.last_seq, 2);

    // 4. Execute packet on `DrivePacketPodExecutor` and settle terminal result + return wakeup!
    let fs = MemoryFsClient::new();
    fs.seed_file(
        "/mnt/google-drive/ide/homelab-drive-packet-automation-slice-b/slice-b-main.patch",
        patch_bytes,
    );
    fs.seed_file(
        "/mnt/google-drive/ide/homelab-drive-packet-automation-slice-b/IMPLEMENTATION_MANIFEST",
        b"# Slice B Manifest\n",
    );
    let proc = ScriptedProcess::default();
    let pushed_main_sha = "da39a3ee5e6b4b0d3255bfef95601890afd80709";
    for _ in 0..5 {
        proc.push_ok("");
    }
    proc.push_ok(&format!("{pushed_main_sha}\n"));
    proc.push_ok("");
    proc.push_ok("");

    let executor = DrivePacketPodExecutor::new(
        DriveIngestExecutorConfig {
            worker_id: "mac-mini-pod-0".into(),
            drive_mount_root: PathBuf::from("/mnt/google-drive"),
            repo_mirror_dir: PathBuf::from("/var/lib/forge/homelab.git"),
            scratch_worktree_root: PathBuf::from("/var/lib/forge/scratch"),
            git_binary: "git".into(),
            git_remote: "origin".into(),
            git_author_name: "Forge Mac Drive Bot".into(),
            git_author_email: "forge-mac-bot@homelab.local".into(),
            git_ssh_command: None,
            plan_commit_subdir: "docs/plans".into(),
            candidate_test_argv: vec!["cargo".into(), "test".into()],
            pull_request_verify_argv: None,
            git_timeout_secs: 60,
            verify_timeout_secs: 300,
        },
        FsService::from_io(fs),
        proc,
    )
    .unwrap();
    let outcome = executor.execute_claimed(&job);

    let settled = service
        .settle(DrivePacketSettleInput {
            request_id: "pg16-settle-1".into(),
            worker_id: "mac-mini-pod-0".into(),
            correlation_id: job.correlation_id,
            lease_token: job.lease_token,
            expected_version: job.version,
            expected_last_seq: job.last_seq,
            idempotency_key: "pg16-settle-idem-1".into(),
            outcome,
        })
        .unwrap();
    assert_eq!(settled.status, "succeeded");
    assert_eq!(settled.sequence, 3);
    assert_eq!(settled.result_revision.as_deref(), Some(pushed_main_sha));
    assert!(settled.main_updated);
    assert!(settled.workspace_wake_enqueued);

    // 5. `PgKernelOutbox` (`forge_event_relay` role) drains `FORGE_WORKSPACES` return event!
    assert_eq!(relay.run_once(16).unwrap(), 1);
    assert_eq!(relay.prune_confirmed(16).unwrap(), 1);
    {
        let events = spy.0.lock().unwrap();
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

    // 6. Inspect PostgreSQL `forge_kernel.{orchestrations, sub_events, artifacts, outbox}` rows!
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let db = cluster.connect("postgres").await.unwrap();
        let head_row = db
            .query_one(
                "SELECT status, current_stage, version, last_seq, lease_token \
                 FROM forge_kernel.orchestrations WHERE correlation_id = $1",
                &[&accepted.correlation_id],
            )
            .await
            .unwrap();
        let status: String = head_row.get(0);
        let stage: String = head_row.get(1);
        let version: i64 = head_row.get(2);
        let last_seq: i64 = head_row.get(3);
        let lease_tok: Option<Uuid> = head_row.get(4);
        assert_eq!(status, "succeeded");
        assert_eq!(stage, "drive.pull_request_pushed");
        assert_eq!(version, 3);
        assert_eq!(last_seq, 3);
        assert!(lease_tok.is_none());

        let events = db
            .query(
                "SELECT seq, node_role, node_kind, node_name, artifact_sha256 \
                 FROM forge_kernel.sub_events WHERE correlation_id = $1 ORDER BY seq ASC",
                &[&accepted.correlation_id],
            )
            .await
            .unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].get::<_, String>(2), "lifecycle.started");
        assert_eq!(events[1].get::<_, String>(2), "stage.leased");
        assert_eq!(events[2].get::<_, String>(2), "lifecycle.succeeded");
        assert_eq!(
            events[2].get::<_, Option<String>>(4).as_deref(),
            Some(settled.receipt_sha256.as_str())
        );

        let unconfirmed_outbox: i64 = db
            .query_one("SELECT count(*) FROM forge_kernel.outbox", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(unconfirmed_outbox, 0);
    });
}
