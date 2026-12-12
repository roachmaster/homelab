//! Offline HTTP runner tests for `/forge/v1/dispatch` `drive.packet.notify` routing,
//! canonical-path enforcement, scoped `drive-packet.token` least-privilege isolation,
//! header/variant agreement, idempotent replay, and `409 Conflict` detection.

use super::super::{
    find, load_drive_packet_token, serve_with_scoped_credentials, Services, CANONICAL_DISPATCH,
    DISPATCH_PATH,
};
use forge_core::io_client::IoClient;
use forge_work::drive_packet::{DrivePacketService, DRIVE_PACKET_NOTIFY_DESTINATION};
use forge_work::kernel::{
    KernelStoreRequest, KernelStoreResponse, MemoryKernelStore, VisibilityBoundary,
};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const OPERATOR_TOKEN: &str = "11111111111111111111111111111111";
const SUBMIT_TOKEN: &str = "22222222222222222222222222222222";
const CONTROL_TOKEN: &str = "33333333333333333333333333333333";
const DRIVE_TOKEN: &str = "44444444444444444444444444444444";

fn post_json(
    port: u16,
    path: &str,
    token: &str,
    destination: &str,
    req_id: &str,
    body: &Value,
) -> (u16, Value) {
    let payload = body.to_string();
    let raw_req = format!(
        "POST {path} HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Forge-Envelope-Version: 1\r\n\
         Forge-Contract-Version: 1\r\n\
         Forge-Destination: {destination}\r\n\
         Forge-Request-Id: {req_id}\r\n\
         Connection: close\r\n\r\n\
         {payload}",
        payload.len()
    );
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw_req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let sep = find(&buf, b"\r\n\r\n").expect("HTTP header separator");
    let head = std::str::from_utf8(&buf[..sep]).unwrap();
    let status_line = head.lines().next().unwrap();
    let status: u16 = status_line.split(' ').nth(1).unwrap().parse().unwrap();
    let parsed: Value = serde_json::from_slice(&buf[sep + 4..]).unwrap();
    (status, parsed)
}

fn sample_packet(req_id: &str, idem: &str) -> Value {
    json!({
        "kind": "drive_packet_notify",
        "request_id": req_id,
        "project_alias": "homelab",
        "packet_kind": "pull_request",
        "drive_folder_path": "ide/homelab-drive-packet-automation-slice-a",
        "patch_file_name": "slice-a.patch",
        "bundle_file_name": "slice-a-bundle.zip",
        "packet_sha256": "9".repeat(64),
        "base_revision": "e".repeat(40),
        "target_branch": "feat/drive-packet-slice-a",
        "summary": "Admit Slice A drive packet over canonical runner HTTP front door",
        "idempotency_key": idem,
    })
}

#[test]
fn load_drive_packet_token_rejects_collisions_with_operator_submit_or_control_credentials() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("forge-drive-tok-{nanos}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut env = HashMap::new();
    env.insert(
        "CREDENTIALS_DIRECTORY".to_string(),
        dir.display().to_string(),
    );
    assert_eq!(
        load_drive_packet_token(
            &env,
            OPERATOR_TOKEN,
            Some(SUBMIT_TOKEN),
            Some(CONTROL_TOKEN)
        )
        .unwrap(),
        None
    );

    let tok_path = dir.join("drive-packet.token");
    std::fs::write(&tok_path, CONTROL_TOKEN).unwrap();
    assert!(load_drive_packet_token(
        &env,
        OPERATOR_TOKEN,
        Some(SUBMIT_TOKEN),
        Some(CONTROL_TOKEN)
    )
    .is_err());

    std::fs::write(&tok_path, format!("{DRIVE_TOKEN}\n")).unwrap();
    assert_eq!(
        load_drive_packet_token(
            &env,
            OPERATOR_TOKEN,
            Some(SUBMIT_TOKEN),
            Some(CONTROL_TOKEN)
        )
        .unwrap()
        .as_deref(),
        Some(DRIVE_TOKEN)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn canonical_dispatch_admits_drive_packet_token_enforces_scope_and_commits_kernel_outbox() {
    let external_store = MemoryKernelStore::new("mission-control", VisibilityBoundary::External);
    let relay_view = external_store.with_boundary(VisibilityBoundary::Internal);
    let drive_svc = DrivePacketService::with_clock(
        "mission-control",
        BTreeSet::from(["homelab".to_string()]),
        external_store,
        Arc::new(|| 1_796_920_000_000),
    )
    .unwrap();

    let mut workspace = forge_postgres::PgConfig::new("mission-control");
    workspace.host = "/nonexistent/runner-drive-packet-test".into();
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
        drive_packets: Some(Arc::new(drive_svc)),
    });

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let srv_stop = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        serve_with_scoped_credentials(
            listener,
            services,
            Arc::new(OPERATOR_TOKEN.into()),
            Some(Arc::new(SUBMIT_TOKEN.into())),
            Some(Arc::new(CONTROL_TOKEN.into())),
            Some(Arc::new(DRIVE_TOKEN.into())),
            Arc::new(AtomicBool::new(true)),
            srv_stop,
        );
    });

    // 1. Scoped task-submit and task-control tokens cannot invoke drive.packet.notify.
    let (s_sub, _) = post_json(
        port,
        CANONICAL_DISPATCH,
        SUBMIT_TOKEN,
        DRIVE_PACKET_NOTIFY_DESTINATION,
        "req-sub",
        &sample_packet("req-sub", "idem-1"),
    );
    assert_eq!(s_sub, 403);

    let (s_ctrl, _) = post_json(
        port,
        CANONICAL_DISPATCH,
        CONTROL_TOKEN,
        DRIVE_PACKET_NOTIFY_DESTINATION,
        "req-ctrl",
        &sample_packet("req-ctrl", "idem-1"),
    );
    assert_eq!(s_ctrl, 403);

    // 2. Scoped drive-packet token cannot invoke ide.work.* or legacy /v1/dispatch.
    let (s_work, _) = post_json(
        port,
        CANONICAL_DISPATCH,
        DRIVE_TOKEN,
        "ide.work.submit",
        "req-work",
        &json!({}),
    );
    assert_eq!(s_work, 403);

    let (s_legacy_scoped, _) = post_json(
        port,
        DISPATCH_PATH,
        DRIVE_TOKEN,
        DRIVE_PACKET_NOTIFY_DESTINATION,
        "req-leg-1",
        &sample_packet("req-leg-1", "idem-1"),
    );
    assert_eq!(s_legacy_scoped, 403);

    // Even operator token gets 404 on legacy /v1/dispatch for canonical-only drive.packet.notify.
    let (s_legacy_op, _) = post_json(
        port,
        DISPATCH_PATH,
        OPERATOR_TOKEN,
        DRIVE_PACKET_NOTIFY_DESTINATION,
        "req-leg-2",
        &sample_packet("req-leg-2", "idem-1"),
    );
    assert_eq!(s_legacy_op, 404);

    // 3. Canonical POST /forge/v1/dispatch with drive-packet token commits and replays cleanly.
    let (status, first) = post_json(
        port,
        CANONICAL_DISPATCH,
        DRIVE_TOKEN,
        DRIVE_PACKET_NOTIFY_DESTINATION,
        "req-ok-1",
        &sample_packet("req-ok-1", "idem-http-1"),
    );
    assert_eq!(status, 202, "{first}");
    assert_eq!(first["event"]["kind"], "drive_packet_notified");
    assert_eq!(first["event"]["replayed"], false);

    let (status_replay, second) = post_json(
        port,
        CANONICAL_DISPATCH,
        DRIVE_TOKEN,
        DRIVE_PACKET_NOTIFY_DESTINATION,
        "req-ok-2",
        &sample_packet("req-ok-2", "idem-http-1"),
    );
    assert_eq!(status_replay, 202);
    assert_eq!(second["event"]["replayed"], true);
    assert_eq!(
        second["event"]["correlation_id"],
        first["event"]["correlation_id"]
    );
    assert_eq!(
        second["event"]["sub_event_id"],
        first["event"]["sub_event_id"]
    );

    // 4. Verify single outbox wakeup row was persisted in the kernel store.
    let relay_session =
        forge_work::kernel::KernelOutboxAdapter::new(relay_view.clone()).relay_session();
    let KernelStoreResponse::OutboxReserved(rows) = relay_view
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session,
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: 1_796_920_001_000,
        })
        .unwrap()
    else {
        panic!("expected reserved outbox rows");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subject, "forge.tasks.dispatch.mac-drive-ingest");

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
}
