//! Loopback HTTP front-door integration tests for `defect.dlq.claim@1` and
//! `defect.dlq.settle@1` over `POST /forge/v1/dispatch`.

use super::super::*;
use forge_work::branch_guardian::dlq::{
    DefectRecord, DefectStatus, DefectTier, MemoryDlqStore, Uuid, DEFECT_DLQ_CLAIM_DESTINATION,
    DEFECT_DLQ_SETTLE_DESTINATION,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const RUNNER_TOKEN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const WORKER_TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn send_http(addr: SocketAddr, raw: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    let text = String::from_utf8(response).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, serde_json::from_str(body).unwrap())
}

fn post_dlq(addr: SocketAddr, token: &str, destination: &str, body: &Value) -> (u16, Value) {
    let encoded = serde_json::to_string(body).unwrap();
    let req = format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Forge-Envelope-Version: 1\r\n\
         Forge-Contract-Version: 1\r\n\
         Forge-Destination: {destination}\r\n\
         Forge-Request-Id: req-dlq-1\r\n\
         Connection: close\r\n\r\n\
         {encoded}",
        encoded.len()
    );
    send_http(addr, &req)
}

#[test]
fn defect_dlq_front_door_enforces_scope_and_dispatches_claim_and_settle_via_bridge() {
    let defect_id = Uuid::from_u128(901);
    let store = Arc::new(MemoryDlqStore::new("mission-control", 1_796_950_000_000));
    store.insert(DefectRecord {
        defect_id,
        owner_id: "mission-control".into(),
        project_alias: "homelab".into(),
        guardian_turn_id: Uuid::from_u128(900),
        failed_tier: DefectTier::Rc,
        healthy_anchor_oid: "a".repeat(40),
        healthy_tree_sha: "1".repeat(40),
        culprit_oid: "b".repeat(40),
        author_agent: "agy".into(),
        source_branch: "refs/heads/feature/agy".into(),
        repro_target: "rc-smoke".into(),
        failure_summary: "order-3 rc-smoke failed".into(),
        failure_artifact_sha256: "f".repeat(64),
        status: DefectStatus::Open,
        assigned_agent: None,
        lease_token: None,
        lease_expires_at_unix_ms: None,
        repair_attempts: 1,
        max_attempts: 2,
        no_progress_streak: 0,
        last_attempt_tree_sha: None,
        resolved_by_oid: None,
        created_at_unix_ms: 1_796_950_000_000,
    });

    let credentials =
        std::env::temp_dir().join(format!("forge-dlq-credentials-{}", Uuid::new_v4()));
    std::fs::create_dir(&credentials).unwrap();
    let env = std::collections::HashMap::from([(
        "CREDENTIALS_DIRECTORY".into(),
        credentials.display().to_string(),
    )]);
    assert!(load_coding_worker_token(&env, &[Some(RUNNER_TOKEN)])
        .unwrap_err()
        .contains("coding-worker.token"));
    std::fs::write(credentials.join("coding-worker.token"), WORKER_TOKEN).unwrap();
    let token = load_coding_worker_token(&env, &[Some(RUNNER_TOKEN)]).unwrap();
    std::fs::remove_dir_all(credentials).unwrap();
    let ingress = DefectDlqIngress::with_store(store.clone(), token);
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let ready = Arc::new(AtomicBool::new(true));
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: None,
        defect_dlq: Some(ingress),
        rc_smoke: None,
        workspace: forge_postgres::PgConfig::new("mission-control"),
        work: None,
        usage: None,
        drive_packets: None,
    });
    let stop_srv = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        serve_with_scoped_credentials(
            listener,
            services,
            Arc::new(RUNNER_TOKEN.into()),
            None,
            None,
            None,
            ready,
            stop_srv,
        );
    });

    // Runner admin token cannot call defect.dlq.* (must use coding-worker scoped credential).
    let (status, _) = post_dlq(
        addr,
        RUNNER_TOKEN,
        DEFECT_DLQ_CLAIM_DESTINATION,
        &json!({"agent": "agy"}),
    );
    assert_eq!(status, 403);

    // Coding-worker credential cannot call unrelated destinations.
    let (status, _) = post_dlq(addr, WORKER_TOKEN, "ide.work.list", &json!({}));
    assert_eq!(status, 403);

    // Coding-worker claims the defect via defect.dlq.claim.
    let (status, claimed) = post_dlq(
        addr,
        WORKER_TOKEN,
        DEFECT_DLQ_CLAIM_DESTINATION,
        &json!({"agent": "agy", "project_alias": "homelab", "lease_ttl_secs": 300}),
    );
    assert_eq!(status, 200);
    assert_eq!(claimed["defect"]["defect_id"], defect_id.to_string());
    assert_eq!(claimed["defect"]["repair_branch"], "refs/heads/feature/agy");
    let lease_token = claimed["defect"]["lease_token"]
        .as_str()
        .unwrap()
        .to_owned();

    // Coding-worker escalates spent budget via defect.dlq.settle.
    let (status, settled) = post_dlq(
        addr,
        WORKER_TOKEN,
        DEFECT_DLQ_SETTLE_DESTINATION,
        &json!({
            "defect_id": defect_id.to_string(),
            "lease_token": lease_token,
            "agent": "agy",
            "action": "escalate_budget_spent",
            "attempt_tree_sha": "4".repeat(40),
            "summary": "budget spent after order-3 repro failures"
        }),
    );
    assert_eq!(status, 200);
    assert_eq!(settled["status"], "unclaimed_pool");
    assert_eq!(settled["reemitted_subject"], "forge.defects.rc.unclaimed");

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    handle.join().unwrap();
}
