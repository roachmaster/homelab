//! End-to-end offline tests for `MacDriveIngestWorker`, `HttpDrivePacketClient`,
//! `MacDriveWorkerConfig`, runner `/forge/v1/dispatch` (`claim` + `settle`),
//! JetStream `InProgress` / `ACK` / `NAK` reconciliation, and `FORGE_WORKSPACES` return wakeups.

use super::{
    HttpDrivePacketClient, MacDriveBrokerPort, MacDriveDelivery, MacDriveIngestWorker,
    MacDriveTurnOutcome, MacDriveWorkerConfig,
};
use crate::runner_http::{serve_with_scoped_credentials, Services};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_core::io_client::IoClient;
use forge_work::drive_packet::{
    decode, fresh_drive_uuid, DrivePacketDispatchPort, DrivePacketRoute, DrivePacketService,
    KernelOutboxAdapter, MAC_DRIVE_INGEST_PROFILE,
};
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, WORKSPACE_STREAM,
    WORKSPACE_SUBJECT,
};
use forge_work::kernel::{ArtifactBlob, MemoryKernelStore, VisibilityBoundary};
use forge_work::worker::drive_ingest::{
    DriveIngestCommandOutput, DriveIngestCommandRequest, DriveIngestExecutorConfig,
    DrivePacketPodExecutor,
};
use serde_json::json;
use std::collections::{BTreeSet, VecDeque};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const OPERATOR_TOKEN: &str = "11111111111111111111111111111111";
const DRIVE_TOKEN: &str = "44444444444444444444444444444444";

#[derive(Clone, Debug, PartialEq, Eq)]
enum BrokerAckAction {
    Progress,
    Ack,
    Retry(Duration),
}

#[derive(Clone, Default)]
struct FakeMacDriveBroker {
    queue: Arc<Mutex<VecDeque<(String, Vec<u8>)>>>,
    actions: Arc<Mutex<Vec<BrokerAckAction>>>,
}

impl FakeMacDriveBroker {
    fn enqueue_event(&self, event: &DeliveryEvent) {
        self.queue
            .lock()
            .unwrap()
            .push_back((event.subject(), event.to_payload().unwrap()));
    }

    fn recorded_actions(&self) -> Vec<BrokerAckAction> {
        self.actions.lock().unwrap().clone()
    }
}

struct FakeDelivery {
    subject: String,
    payload: Vec<u8>,
    actions: Arc<Mutex<Vec<BrokerAckAction>>>,
}

impl MacDriveDelivery for FakeDelivery {
    fn subject(&self) -> &str {
        &self.subject
    }

    fn payload(&self) -> &[u8] {
        &self.payload
    }

    fn progress(&self) -> Result<(), String> {
        self.actions.lock().unwrap().push(BrokerAckAction::Progress);
        Ok(())
    }

    fn ack(&self) -> Result<(), String> {
        self.actions.lock().unwrap().push(BrokerAckAction::Ack);
        Ok(())
    }

    fn retry_after(&self, delay: Duration) -> Result<(), String> {
        self.actions
            .lock()
            .unwrap()
            .push(BrokerAckAction::Retry(delay));
        Ok(())
    }
}

impl MacDriveBrokerPort for FakeMacDriveBroker {
    fn pull_next(
        &mut self,
        _wait: Duration,
    ) -> Result<Option<Box<dyn MacDriveDelivery + '_>>, String> {
        let Some((subject, payload)) = self.queue.lock().unwrap().pop_front() else {
            return Ok(None);
        };
        Ok(Some(Box::new(FakeDelivery {
            subject,
            payload,
            actions: Arc::clone(&self.actions),
        })))
    }
}

#[derive(Clone, Default)]
struct ScriptedProcess {
    replies: Arc<Mutex<VecDeque<DriveIngestCommandOutput>>>,
    calls: Arc<Mutex<Vec<DriveIngestCommandRequest>>>,
}

impl ScriptedProcess {
    fn push_ok(&self, stdout: &str) {
        self.replies
            .lock()
            .unwrap()
            .push_back(DriveIngestCommandOutput {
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

    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.lock().unwrap().push(request);
        Ok(self
            .replies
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

#[test]
fn config_parser_enforces_strict_json_dispatch_url_and_isolated_paths() {
    let valid = json!({
        "worker_id": "mac-mini-0",
        "dispatch_url": "https://runner.homelab.local:18083/forge/v1/dispatch",
        "credential_file": "/run/secrets/drive-packet.token",
        "jetstream_url": "nats://forge-jetstream.cicd.svc.cluster.local:4222",
        "jetstream_credential_dir": "/run/secrets/forge-js-worker",
        "drive_mount_root": "/Volumes/GoogleDrive/MyDrive",
        "repo_mirror_dir": "/var/lib/forge/homelab-mirror.git",
        "scratch_worktree_root": "/var/lib/forge/scratch-wt",
        "candidate_test_argv": ["cargo", "test", "--workspace"],
    });
    let cfg = MacDriveWorkerConfig::from_json_bytes(valid.to_string().as_bytes()).unwrap();
    assert_eq!(cfg.executor.worker_id, "mac-mini-0");
    assert_eq!(cfg.lease_ttl_secs, 300);

    let mut bad_url = valid.clone();
    bad_url["dispatch_url"] = json!("https://runner.homelab.local:18083/v1/dispatch");
    assert!(MacDriveWorkerConfig::from_json_bytes(bad_url.to_string().as_bytes()).is_err());

    let mut extra_field = valid;
    extra_field["unknown"] = json!(1);
    assert!(MacDriveWorkerConfig::from_json_bytes(extra_field.to_string().as_bytes()).is_err());
}

#[test]
fn mac_worker_consumes_jetstream_claims_and_settles_over_http_and_emits_workspace_wake_on_main() {
    let external_store = MemoryKernelStore::new("mission-control", VisibilityBoundary::External);
    let relay_store = external_store.with_boundary(VisibilityBoundary::Internal);
    let svc = Arc::new(
        DrivePacketService::with_clock(
            "mission-control",
            BTreeSet::from(["homelab".to_string()]),
            external_store,
            Arc::new(|| 1_796_950_000_000),
        )
        .unwrap(),
    );

    // 1. Seed staged Google Drive patch and admit a `pull_request` packet targeting `main`.
    let patch_bytes = b"diff --git a/Cargo.toml b/Cargo.toml\n";
    let patch_sha = ArtifactBlob::from_bytes("text/plain", patch_bytes.to_vec())
        .unwrap()
        .sha256;
    let notify_body = json!({
        "kind": "drive_packet_notify",
        "request_id": "req-notify-1",
        "project_alias": "homelab",
        "packet_kind": "pull_request",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-b",
        "patch_file_name": "slice-b.patch",
        "packet_sha256": patch_sha,
        "base_revision": "ee58a1399edcca5fe5e2625ec973c2f9cab648a4",
        "target_branch": "main",
        "summary": "Land Slice B Mac mini consumer and pod executor on main",
        "idempotency_key": "e2e-slice-b-http-1",
    });
    let notify_cmd = decode(DrivePacketRoute::Notify, "req-notify-1", &notify_body).unwrap();
    let accepted = svc
        .dispatch(DrivePacketRoute::Notify, "req-notify-1", notify_cmd)
        .unwrap();

    // 2. Relay drains `forge_kernel.outbox` -> publishes `FORGE_TASKS` wakeup to JetStream double.
    let relay_spy = MultiStreamSpyPublisher::default();
    let relay = OutboxRelay::new(KernelOutboxAdapter::new(relay_store), relay_spy.clone());
    assert_eq!(relay.run_once(16).unwrap(), 1);
    let initial_events = relay_spy.0.lock().unwrap().clone();
    assert_eq!(initial_events.len(), 1);

    let broker = FakeMacDriveBroker::default();
    broker.enqueue_event(&initial_events[0]);
    // Enqueue a duplicate redelivery right behind it to prove idempotent AlreadyTerminal ACK!
    broker.enqueue_event(&initial_events[0]);

    // 3. Spin up canonical loopback `runner_http` front door scoped with `drive-packet.token`.
    let mut workspace = forge_postgres::PgConfig::new("mission-control");
    workspace.host = "/nonexistent/mac-drive-http-test".into();
    let services = Arc::new(Services {
        workspace,
        work: None,
        usage: None,
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: None,
        defect_dlq: None,
        rc_smoke: None,
        drive_packets: Some(svc),
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let srv_stop = Arc::clone(&stop);
    let server_thread = std::thread::spawn(move || {
        serve_with_scoped_credentials(
            listener,
            services,
            Arc::new(OPERATOR_TOKEN.into()),
            None,
            None,
            Some(Arc::new(DRIVE_TOKEN.into())),
            Arc::new(AtomicBool::new(true)),
            srv_stop,
        );
    });

    let cred_dir = std::env::temp_dir().join(format!("mac-drive-cred-{}", fresh_drive_uuid()));
    std::fs::create_dir_all(&cred_dir).unwrap();
    let cred_file = cred_dir.join("drive-packet.token");
    std::fs::write(&cred_file, format!("{DRIVE_TOKEN}\n")).unwrap();

    // 4. Compose `MacDriveIngestWorker` over HTTP client, `MemoryFsClient`, and fake process.
    let fs = MemoryFsClient::new();
    fs.seed_file(
        "/mnt/google-drive/ide/homelab-drive-packet-automation-slice-b/slice-b.patch",
        patch_bytes,
    );
    let proc = ScriptedProcess::default();
    let new_main_sha = "356a192b7913b04c54574d18c28d46e6395428ab";
    // fetch, worktree add, apply --check, apply --index, commit
    for _ in 0..5 {
        proc.push_ok("");
    }
    proc.push_ok(&format!("{new_main_sha}\n"));
    proc.push_ok("");
    proc.push_ok("");

    let exec_cfg = DriveIngestExecutorConfig {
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
    };
    let executor =
        DrivePacketPodExecutor::new(exec_cfg, FsService::from_io(fs), proc.clone()).unwrap();
    let http_client = HttpDrivePacketClient::new(
        format!("http://127.0.0.1:{port}/forge/v1/dispatch"),
        &cred_file,
    );
    let mut worker = MacDriveIngestWorker::new(
        broker.clone(),
        http_client,
        executor,
        180,
        Duration::from_millis(50),
        false,
    );

    // Turn 1: Claims over HTTP, sends heartbeats, pushes main, settles over HTTP, and ACKs.
    let turn1 = worker.run_once().unwrap();
    let MacDriveTurnOutcome::Executed {
        correlation_id,
        settled,
    } = turn1
    else {
        panic!("expected Executed turn outcome");
    };
    assert_eq!(correlation_id, accepted.correlation_id);
    assert_eq!(settled.status, "succeeded");
    assert_eq!(settled.result_revision.as_deref(), Some(new_main_sha));
    assert!(settled.main_updated);
    assert!(settled.workspace_wake_enqueued);
    assert_eq!(proc.calls.lock().unwrap().len(), 8);

    // Turn 2: Duplicate redelivery sees AlreadyTerminal("succeeded") and ACKs cleanly.
    let turn2 = worker.run_once().unwrap();
    assert_eq!(
        turn2,
        MacDriveTurnOutcome::ResolvedDuplicate {
            correlation_id: accepted.correlation_id,
            status: "succeeded".into(),
        }
    );
    assert_eq!(proc.calls.lock().unwrap().len(), 8);

    // Verify broker saw InProgress heartbeats followed by 2 clean ACKs and zero retries.
    let actions = broker.recorded_actions();
    assert!(actions.contains(&BrokerAckAction::Progress));
    assert_eq!(
        actions
            .iter()
            .filter(|a| **a == BrokerAckAction::Ack)
            .count(),
        2
    );

    // 5. OutboxRelay drains the return event onto `FORGE_WORKSPACES` (`forge.workspaces.wake`)!
    assert_eq!(relay.run_once(16).unwrap(), 1);
    let all_events = relay_spy.0.lock().unwrap().clone();
    assert_eq!(all_events.len(), 2);
    assert_eq!(
        all_events[0].kind,
        DeliveryKind::TaskDispatch {
            task_id: accepted.correlation_id,
            profile: MAC_DRIVE_INGEST_PROFILE.into(),
        }
    );
    assert_eq!(all_events[1].stream(), WORKSPACE_STREAM);
    assert_eq!(all_events[1].subject(), WORKSPACE_SUBJECT);
    assert_eq!(
        all_events[1].kind,
        DeliveryKind::WorkspaceWake {
            project: "homelab".into(),
        }
    );

    stop.store(true, Ordering::SeqCst);
    let _ = server_thread.join();
    let _ = std::fs::remove_dir_all(&cred_dir);
}

#[test]
fn checked_in_mac_drive_iac_templates_validate_and_enforce_loopback_tunnel_boundary() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .expect("canonicalize repository root");
    let examples = repo_root.join("src/resources/deploy/k8s/examples");

    let cfg_bytes = std::fs::read(examples.join("mac-drive-worker.example.json"))
        .expect("mac-drive-worker.example.json must exist");
    let parsed = MacDriveWorkerConfig::from_json_bytes(&cfg_bytes)
        .expect("mac-drive-worker.example.json must satisfy strict MacDriveWorkerConfig schema");
    assert_eq!(
        parsed.dispatch_url,
        "http://127.0.0.1:18083/forge/v1/dispatch"
    );
    assert_eq!(parsed.jetstream_url, "nats://127.0.0.1:14222");

    let ssh_conf = std::fs::read_to_string(examples.join("mac-drive-ssh.example.conf"))
        .expect("mac-drive-ssh.example.conf must exist");
    assert!(ssh_conf.contains("198.51.100.10"));
    assert!(ssh_conf.contains("ExitOnForwardFailure yes"));
    assert!(ssh_conf.contains("LocalForward 127.0.0.1:18083 127.0.0.1:18083"));
    assert!(ssh_conf.contains("LocalForward 127.0.0.1:14222 "));
    assert!(!ssh_conf.contains("192.168."));

    let tunnel_plist =
        std::fs::read_to_string(examples.join("com.forgelab.forge-mac-drive-tunnel.plist"))
            .expect("tunnel LaunchDaemon plist must exist");
    assert!(tunnel_plist.contains("<string>com.forgelab.forge-mac-drive-tunnel</string>"));
    assert!(
        !tunnel_plist.contains("<key>UserName</key>"),
        "UID 0 tunnel daemon must not drop privileges so macOS TN3179 permits LAN SSH egress"
    );
    assert!(tunnel_plist.contains("__FORGE_ROOT_SSH_CONF__"));

    let worker_plist =
        std::fs::read_to_string(examples.join("com.forgelab.forge-mac-drive-worker.plist"))
            .expect("worker LaunchDaemon plist must exist");
    assert!(worker_plist.contains("<string>com.forgelab.forge-mac-drive-worker</string>"));
    assert!(worker_plist.contains("<key>UserName</key>"));
    assert!(worker_plist.contains("__FORGE_MAC_USER__"));
    assert!(worker_plist.contains("__FORGE_DRIVE_MOUNT_ROOT__"));

    let installer = repo_root.join("tools/macos/install-forge-mac-drive-worker");
    let installer_src =
        std::fs::read_to_string(&installer).expect("install-forge-mac-drive-worker must exist");
    assert!(installer_src.contains("--validate-config"));
    assert!(!installer_src.contains("192.168."));
}

#[test]
fn q17_slice4_http_drive_client_and_worker_cover_error_mappings_and_idle_poll() {
    use super::client::DrivePacketClientPort;
    use forge_work::drive_packet::{
        DrivePacketClaimDisposition, DrivePacketClaimInput, DrivePacketError,
        DrivePacketSettleInput, MAC_DRIVE_INGEST_SUBJECT,
    };
    use forge_work::event_delivery::DELIVERY_SCHEMA_VERSION;
    use std::io::{Read, Write};

    let tmp = std::env::temp_dir().join(format!("forge-mac-drive-s4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // 1. HttpDrivePacketClient: missing cred file, invalid token, unreachable, and 400/401/403/404/409/500 responses
    let missing_client = HttpDrivePacketClient::new("http://127.0.0.1:1/forge/v1/dispatch", &tmp.join("missing.token"));
    let claim_input = DrivePacketClaimInput {
        request_id: fresh_drive_uuid().to_string(),
        worker_id: "mac-s4".into(),
        lease_token: fresh_drive_uuid(),
        lease_ttl_secs: 30,
        target_correlation_id: None,
        idempotency_key: "idem-s4-1".into(),
    };
    assert!(matches!(
        missing_client.claim(claim_input.clone()),
        Err(DrivePacketError::Unavailable(_))
    ));

    let bad_tok_path = tmp.join("bad.token");
    std::fs::write(&bad_tok_path, "not-valid-hex").unwrap();
    let bad_tok_client = HttpDrivePacketClient::new("http://127.0.0.1:1/forge/v1/dispatch", &bad_tok_path);
    assert!(matches!(
        bad_tok_client.claim(claim_input.clone()),
        Err(DrivePacketError::Rejected { status: 401, .. })
    ));

    let good_tok_path = tmp.join("good.token");
    std::fs::write(&good_tok_path, DRIVE_TOKEN).unwrap();
    let unreachable_client = HttpDrivePacketClient::new("http://127.0.0.1:1/forge/v1/dispatch", &good_tok_path);
    assert!(matches!(
        unreachable_client.claim(claim_input.clone()),
        Err(DrivePacketError::Unavailable(_))
    ));

    // Loopback server returning each mapped HTTP error status
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let statuses = [400u16, 401, 403, 404, 409, 502];
    let server = std::thread::spawn(move || {
        for status in statuses {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = format!(r#"{{"event":{{"reason":"err-{status}"}}}}"#);
            let resp = format!(
                "HTTP/1.1 {status} Err\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
        }
    });
    let http_client = HttpDrivePacketClient::new(
        format!("http://127.0.0.1:{port}/forge/v1/dispatch"),
        &good_tok_path,
    );
    assert!(matches!(http_client.claim(claim_input.clone()), Err(DrivePacketError::Rejected { status: 400, .. })));
    assert!(matches!(http_client.claim(claim_input.clone()), Err(DrivePacketError::Rejected { status: 401, .. })));
    assert!(matches!(http_client.claim(claim_input.clone()), Err(DrivePacketError::Rejected { status: 403, .. })));
    assert!(matches!(http_client.claim(claim_input.clone()), Err(DrivePacketError::Rejected { status: 404, .. })));
    assert!(matches!(http_client.claim(claim_input.clone()), Err(DrivePacketError::Rejected { status: 409, .. })));
    assert!(matches!(http_client.claim(claim_input.clone()), Err(DrivePacketError::Unavailable(_))));
    server.join().unwrap();

    // 2. Arc<T>: DrivePacketClientPort delegation & MacDriveIngestWorker error/idle/active-elsewhere/empty paths
    struct ScriptedClient(Mutex<VecDeque<Result<DrivePacketClaimDisposition, DrivePacketError>>>);
    impl DrivePacketClientPort for ScriptedClient {
        fn claim(
            &self,
            _input: DrivePacketClaimInput,
        ) -> Result<DrivePacketClaimDisposition, DrivePacketError> {
            self.0
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Ok(DrivePacketClaimDisposition::Empty))
        }
        fn settle(
            &self,
            _input: DrivePacketSettleInput,
        ) -> Result<forge_work::drive_packet::DrivePacketSettled, DrivePacketError> {
            Err(DrivePacketError::Unavailable("settle failed".into()))
        }
    }

    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let svc: Arc<dyn DrivePacketDispatchPort> = Arc::new(
        DrivePacketService::new(
            "mission-control",
            BTreeSet::from(["homelab".into()]),
            store,
        )
        .unwrap(),
    );
    assert_eq!(
        DrivePacketClientPort::claim(&svc, claim_input.clone()).unwrap(),
        DrivePacketClaimDisposition::Empty
    );

    let broker = FakeMacDriveBroker::default();
    let scripted_client = ScriptedClient(Mutex::new(VecDeque::from([
        // 1. claim error -> NAK 5s
        Err(DrivePacketError::Unavailable("db down".into())),
        // 2. ActiveElsewhere -> NAK 10s
        Ok(DrivePacketClaimDisposition::ActiveElsewhere {
            correlation_id: fresh_drive_uuid(),
        }),
        // 3. Empty -> ACK + Idle
        Ok(DrivePacketClaimDisposition::Empty),
        // 4. idle_poll with poll_when_idle=true -> Empty -> Idle
        Ok(DrivePacketClaimDisposition::Empty),
    ])));
    let exec_cfg = DriveIngestExecutorConfig {
        worker_id: "mac-s4".into(),
        drive_mount_root: tmp.join("mount"),
        repo_mirror_dir: tmp.join("mirror.git"),
        scratch_worktree_root: tmp.join("scratch"),
        git_binary: "git".into(),
        git_remote: "origin".into(),
        git_author_name: "Forge Mac Bot".into(),
        git_author_email: "bot@homelab.local".into(),
        git_ssh_command: None,
        plan_commit_subdir: "docs/plans".into(),
        candidate_test_argv: vec!["cargo".into(), "test".into()],
        pull_request_verify_argv: None,
        git_timeout_secs: 60,
        verify_timeout_secs: 300,
    };
    let executor = DrivePacketPodExecutor::new(
        exec_cfg,
        FsService::from_io(MemoryFsClient::new()),
        ScriptedProcess::default(),
    )
    .expect("executor");
    let mut worker = MacDriveIngestWorker::new(
        broker.clone(),
        scripted_client,
        executor,
        30,
        Duration::from_millis(50),
        true,
    );
    let _ = worker.broker_mut();

    // Bad subject -> NAK 30s + Err
    broker
        .queue
        .lock()
        .unwrap()
        .push_back(("wrong.subject".into(), b"{}".to_vec()));
    assert!(worker.run_once().is_err());

    // Invalid JSON payload -> NAK 30s + Err
    broker
        .queue
        .lock()
        .unwrap()
        .push_back((MAC_DRIVE_INGEST_SUBJECT.into(), b"{bad".to_vec()));
    assert!(worker.run_once().is_err());

    // Wrong DeliveryKind -> NAK 30s + Err
    let wrong_kind = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: fresh_drive_uuid(),
        kind: DeliveryKind::WorkspaceWake {
            project: "homelab".into(),
        },
    };
    broker
        .queue
        .lock()
        .unwrap()
        .push_back((MAC_DRIVE_INGEST_SUBJECT.into(), wrong_kind.to_payload().unwrap()));
    assert!(worker.run_once().is_err());

    // Wrong profile -> NAK 30s + Err
    let wrong_prof = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: fresh_drive_uuid(),
        kind: DeliveryKind::TaskDispatch {
            task_id: fresh_drive_uuid(),
            profile: "other-profile".into(),
        },
    };
    broker
        .queue
        .lock()
        .unwrap()
        .push_back((MAC_DRIVE_INGEST_SUBJECT.into(), wrong_prof.to_payload().unwrap()));
    assert!(worker.run_once().is_err());

    // Valid dispatch -> claim Err, ActiveElsewhere, Empty
    let valid_ev = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: fresh_drive_uuid(),
        kind: DeliveryKind::TaskDispatch {
            task_id: fresh_drive_uuid(),
            profile: MAC_DRIVE_INGEST_PROFILE.into(),
        },
    };
    broker.enqueue_event(&valid_ev);
    assert!(worker.run_once().is_err());
    broker.enqueue_event(&valid_ev);
    assert!(matches!(
        worker.run_once().unwrap(),
        MacDriveTurnOutcome::DeferredActiveLease { .. }
    ));
    broker.enqueue_event(&valid_ev);
    assert_eq!(worker.run_once().unwrap(), MacDriveTurnOutcome::Idle);
    // Idle poll when queue is empty and poll_when_idle=true -> Idle
    assert_eq!(worker.run_once().unwrap(), MacDriveTurnOutcome::Idle);

    // Worker with poll_when_idle=false immediately returns Idle without claiming
    let exec_cfg2 = DriveIngestExecutorConfig {
        worker_id: "mac-s4-nopoll".into(),
        drive_mount_root: tmp.join("mount"),
        repo_mirror_dir: tmp.join("mirror.git"),
        scratch_worktree_root: tmp.join("scratch"),
        git_binary: "git".into(),
        git_remote: "origin".into(),
        git_author_name: "Forge Mac Bot".into(),
        git_author_email: "bot@homelab.local".into(),
        git_ssh_command: None,
        plan_commit_subdir: "docs/plans".into(),
        candidate_test_argv: vec!["cargo".into(), "test".into()],
        pull_request_verify_argv: None,
        git_timeout_secs: 60,
        verify_timeout_secs: 300,
    };
    let mut no_poll_worker = MacDriveIngestWorker::new(
        FakeMacDriveBroker::default(),
        ScriptedClient(Mutex::new(VecDeque::new())),
        DrivePacketPodExecutor::new(
            exec_cfg2,
            FsService::from_io(MemoryFsClient::new()),
            ScriptedProcess::default(),
        )
        .expect("executor2"),
        30,
        Duration::from_millis(50),
        false,
    );
    assert_eq!(no_poll_worker.run_once().unwrap(), MacDriveTurnOutcome::Idle);

    let _ = std::fs::remove_dir_all(&tmp);
}
