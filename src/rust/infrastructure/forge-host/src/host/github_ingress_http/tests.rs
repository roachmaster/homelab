//! End-to-end loopback integration and config contract tests for `forge-github-ingress`
//! (`GitHubIngressHttpConfig`, `GitHubIngressHttpServer`, `UreqFrontDoorClient`,
//! `runner_http::serve_with_scoped_credentials`, and `MemoryKernelStore` coalescing).

use super::*;
use crate::runner_http::{serve_with_scoped_credentials, GitHubObserverIngress, Services};
use forge_core::io_client::IoClient;
use forge_postgres::PgConfig;
use forge_work::branch_publish::{
    record_branch_published, BranchPublishRecordInput, SOURCE_WORKSPACE_PUBLISH,
};
use forge_work::event_delivery::{
    GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_RC_EVALUATE_SUBJECT,
    GUARDIAN_RELEASE_EVALUATE_SUBJECT, GUARDIAN_STREAM,
};
use forge_work::github_ingress::{
    compute_hmac_sha256_header, GitHubIngestService, GitHubWebhookAdapter, GITHUB_DELIVERY_HEADER,
    GITHUB_EVENT_HEADER, MAX_GITHUB_WEBHOOK_BYTES, SIGNATURE_HEADER,
};
use forge_work::kernel::{
    KernelStoreRequest, KernelStoreResponse, MemoryKernelStore, VisibilityBoundary,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

const OPERATOR_TOKEN: &str = "11111111111111111111111111111111";
const OBSERVER_TOKEN: &str = "55555555555555555555555555555555";
const OBSERVER_HMAC: &[u8] = b"slice3-observer-hmac-secret-key-01";
const INGRESS_TOKEN: &str = "66666666666666666666666666666666";
const INGRESS_DISPATCH_HMAC: &[u8] = b"edge-to-runner-dispatch-hmac-key-02";
const GITHUB_WEBHOOK_HMAC: &[u8] = b"github-saas-edge-webhook-secret-03";

static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

fn temp_secret_dir() -> std::path::PathBuf {
    let seq = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "forge-gh-ingress-http-{}-{seq}",
        std::process::id()
    ))
}

fn send_http(addr: SocketAddr, raw: &[u8]) -> (u16, String, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let sep = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP header separator");
    let head = String::from_utf8(buf[..sep].to_vec()).unwrap();
    let status: u16 = head
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    (status, head, buf[sep + 4..].to_vec())
}

fn post_webhook(
    addr: SocketAddr,
    delivery: Option<&str>,
    event: Option<&str>,
    sig: Option<&str>,
    body: &[u8],
) -> (u16, String, Vec<u8>) {
    let mut req = format!(
        "POST {WEBHOOK_PATH} HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n",
        body.len()
    );
    if let Some(d) = delivery {
        req.push_str(&format!("{GITHUB_DELIVERY_HEADER}: {d}\r\n"));
    }
    if let Some(ev) = event {
        req.push_str(&format!("{GITHUB_EVENT_HEADER}: {ev}\r\n"));
    }
    if let Some(s) = sig {
        req.push_str(&format!("{SIGNATURE_HEADER}: {s}\r\n"));
    }
    req.push_str("Connection: close\r\n\r\n");
    let mut raw = req.into_bytes();
    raw.extend_from_slice(body);
    send_http(addr, &raw)
}

#[test]
fn config_validates_strict_json_disjoint_files_and_hex_dispatch_token() {
    let dir = temp_secret_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let wh_path = dir.join("github-webhook.hmac");
    let tok_path = dir.join("github-ingress.token");
    let hmac_path = dir.join("github-ingress.hmac");

    std::fs::write(&wh_path, GITHUB_WEBHOOK_HMAC).unwrap();
    std::fs::write(&tok_path, format!("{INGRESS_TOKEN}\n")).unwrap();
    std::fs::write(&hmac_path, INGRESS_DISPATCH_HMAC).unwrap();

    let cfg_json = json!({
        "bind_addr": "127.0.0.1:18084",
        "dispatch_base_url": "http://127.0.0.1:18083/",
        "repositories": { "roachmaster/homelab": "homelab" },
        "webhook_hmac_file": wh_path.display().to_string(),
        "dispatch_token_file": tok_path.display().to_string(),
        "dispatch_hmac_file": hmac_path.display().to_string(),
        "replay_capacity": 512,
        "dispatch_timeout_secs": 10
    });
    let parsed = GitHubIngressHttpConfig::from_json_bytes(cfg_json.to_string().as_bytes()).unwrap();
    assert_eq!(parsed.dispatch_base_url, "http://127.0.0.1:18083");
    let loaded = parsed.load_webhook_config().unwrap();
    assert_eq!(loaded.dispatch_bearer_token, INGRESS_TOKEN);
    assert_eq!(loaded.replay_capacity, 512);

    // Reject duplicate keys, relative credential paths, or token colliding with HMAC.
    assert!(GitHubIngressHttpConfig::from_json_bytes(
        br#"{"bind_addr":"127.0.0.1:18084","bind_addr":"127.0.0.1:18085"}"#
    )
    .is_err());

    let mut relative = cfg_json.clone();
    relative["webhook_hmac_file"] = json!("relative/secret");
    assert!(GitHubIngressHttpConfig::from_json_bytes(relative.to_string().as_bytes()).is_err());

    std::fs::write(&wh_path, INGRESS_TOKEN).unwrap();
    assert!(parsed.load_webhook_config().is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn edge_http_server_handles_large_pushes_replays_deletions_pings_and_coalesces_with_kernel() {
    // 1. Spin up real runner front door with BOTH observer and ingress scoped credentials.
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let service = Arc::new(
        GitHubIngestService::with_clock(
            "mission-control",
            BTreeSet::from(["homelab".into()]),
            BTreeSet::from(["roachmaster/homelab".into()]),
            store.clone(),
            Arc::new(|| 1_796_980_000_000),
        )
        .unwrap(),
    );
    let runner_ingress = GitHubObserverIngress::with_service_callers(
        service,
        vec![
            (OBSERVER_TOKEN.into(), OBSERVER_HMAC.to_vec()),
            (INGRESS_TOKEN.into(), INGRESS_DISPATCH_HMAC.to_vec()),
        ],
    );
    let mut workspace = PgConfig::new("mission-control");
    workspace.host = "/nonexistent/github-ingress-e2e-test".into();
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: Some(runner_ingress),
        defect_dlq: None,
        rc_smoke: None,
        workspace,
        work: None,
        usage: None,
        drive_packets: None,
    });
    let runner_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let runner_port = runner_listener.local_addr().unwrap().port();
    let runner_stop = Arc::new(AtomicBool::new(false));
    let runner_stop_bg = Arc::clone(&runner_stop);
    let runner_thread = std::thread::spawn(move || {
        serve_with_scoped_credentials(
            runner_listener,
            services,
            Arc::new(OPERATOR_TOKEN.into()),
            None,
            None,
            None,
            Arc::new(AtomicBool::new(true)),
            runner_stop_bg,
        );
    });

    // 2. Spin up edge GitHubIngressHttpServer forwarding solely to POST /forge/v1/dispatch.
    let webhook_cfg = forge_work::github_ingress::GitHubWebhookConfig::single_repository(
        "roachmaster/homelab",
        "homelab",
        GITHUB_WEBHOOK_HMAC.to_vec(),
        INGRESS_TOKEN,
        INGRESS_DISPATCH_HMAC.to_vec(),
    );
    let adapter = Arc::new(
        GitHubWebhookAdapter::new(
            webhook_cfg,
            UreqFrontDoorClient::new(
                format!("http://127.0.0.1:{runner_port}"),
                Duration::from_secs(5),
            ),
        )
        .unwrap(),
    );
    let edge = GitHubIngressHttpServer::bind("127.0.0.1:0".parse().unwrap(), adapter).unwrap();
    let edge_addr = edge.addr();
    let edge_srv = Arc::new(edge);
    let edge_bg = Arc::clone(&edge_srv);
    let edge_thread = std::thread::spawn(move || edge_bg.serve_until_shutdown());

    // 3. Healthz / readyz probes + method / path guards.
    let (s_hz, _, _) = send_http(
        edge_addr,
        b"GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(s_hz, 200);
    let (s_rz, _, _) = send_http(
        edge_addr,
        b"GET /readyz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(s_rz, 200);
    let (s_get_wh, head_get_wh, _) = send_http(
        edge_addr,
        b"GET /webhooks/github HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert_eq!(s_get_wh, 405);
    assert!(head_get_wh.contains("Allow: POST"));
    let (s_404, _, _) = send_http(
        edge_addr,
        b"POST /other HTTP/1.1\r\nHost: 127.0.0.1\r\n\
          Content-Length: 2\r\nConnection: close\r\n\r\n{}",
    );
    assert_eq!(s_404, 404);

    // 4. Oversized (> 256 KiB) Content-Length rejected 413; unsigned/wrong HMAC 403.
    let over_hdr = format!(
        "POST {WEBHOOK_PATH} HTTP/1.1\r\nHost: 127.0.0.1\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        MAX_GITHUB_WEBHOOK_BYTES + 1
    );
    let (s_413, _, _) = send_http(edge_addr, over_hdr.as_bytes());
    assert_eq!(s_413, 413);

    // 5. Realistic > 16 KiB (~40 KiB) multi-commit GitHub push webhook on refs/heads/rc
    //    passes 256 KiB outer HMAC check, projects < 1 KiB inner dispatch, returns 202!
    let padding = "x".repeat(36 * 1024);
    let large_push = serde_json::to_vec(&json!({
        "ref": "refs/heads/rc",
        "before": "1".repeat(40),
        "after": "2".repeat(40),
        "deleted": false,
        "repository": { "full_name": "roachmaster/homelab" },
        "commits": [{ "id": "2".repeat(40), "message": padding }]
    }))
    .unwrap();
    assert!(large_push.len() > 36 * 1024);
    let sig_large = compute_hmac_sha256_header(GITHUB_WEBHOOK_HMAC, &large_push).unwrap();
    let d_rc = "11111111-2222-4333-8444-555555555555";

    // Wrong signature rejected 403 before dispatch.
    let bad_sig = compute_hmac_sha256_header(b"wrong-webhook-secret-key", &large_push).unwrap();
    let (s_bad, _, _) = post_webhook(
        edge_addr,
        Some(d_rc),
        Some("push"),
        Some(&bad_sig),
        &large_push,
    );
    assert_eq!(s_bad, 403);

    // Valid signature accepted 202.
    let (s_202, _, body_202) = post_webhook(
        edge_addr,
        Some(d_rc),
        Some("push"),
        Some(&sig_large),
        &large_push,
    );
    assert_eq!(s_202, 202);
    let resp_202: Value = serde_json::from_slice(&body_202).unwrap();
    assert_eq!(resp_202["status"], "accepted");

    // 6. Exact X-GitHub-Delivery replay short-circuits at the edge with 204 No Content.
    let (s_dup, _, dup_bytes) = post_webhook(
        edge_addr,
        Some(d_rc),
        Some("push"),
        Some(&sig_large),
        &large_push,
    );
    assert_eq!(s_dup, 204);
    assert!(dup_bytes.is_empty());

    // 7. Ping, unwatched ref, and branch deletion (`deleted: true` / `after == 0{40}`) -> 204.
    let ping_body =
        br#"{"zen":"Keep it logically awesome.","repository":{"full_name":"roachmaster/homelab"}}"#;
    let sig_ping = compute_hmac_sha256_header(GITHUB_WEBHOOK_HMAC, ping_body).unwrap();
    let (s_ping, _, _) = post_webhook(
        edge_addr,
        Some("22222222-2222-4333-8444-555555555555"),
        Some("ping"),
        Some(&sig_ping),
        ping_body,
    );
    assert_eq!(s_ping, 204);

    let del_body = serde_json::to_vec(&json!({
        "ref": "refs/heads/feature/muse",
        "before": "3".repeat(40),
        "after": "0".repeat(40),
        "deleted": true,
        "repository": { "full_name": "roachmaster/homelab" }
    }))
    .unwrap();
    let sig_del = compute_hmac_sha256_header(GITHUB_WEBHOOK_HMAC, &del_body).unwrap();
    let (s_del, _, _) = post_webhook(
        edge_addr,
        Some("33333333-2222-4333-8444-555555555555"),
        Some("push"),
        Some(&sig_del),
        &del_body,
    );
    assert_eq!(s_del, 204);

    let tag_body = serde_json::to_vec(&json!({
        "ref": "refs/tags/v0.1.0",
        "before": "0".repeat(40),
        "after": "4".repeat(40),
        "repository": { "full_name": "roachmaster/homelab" }
    }))
    .unwrap();
    let sig_tag = compute_hmac_sha256_header(GITHUB_WEBHOOK_HMAC, &tag_body).unwrap();
    let (s_tag, _, _) = post_webhook(
        edge_addr,
        Some("44444444-2222-4333-8444-555555555555"),
        Some("push"),
        Some(&sig_tag),
        &tag_body,
    );
    assert_eq!(s_tag, 204);

    // 8. Dual-wakeup coalescing: pre-record internal workspace_publish for feature/grok,
    //    then deliver GitHub webhook for the exact same (repo, ref, after_oid) -> 202 Accepted,
    //    and kernel outbox contains ONLY 2 rows total (rc + deduplicated feature/grok)!
    let grok_oid = "7".repeat(40);
    record_branch_published(
        &store,
        "mission-control",
        BranchPublishRecordInput {
            project_alias: "homelab".into(),
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/grok".into(),
            before_oid: "6".repeat(40),
            after_oid: grok_oid.clone(),
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("grok".into()),
            actor_id: "forge-ws-grok".into(),
            tree_sha: Some("8".repeat(40)),
            verification_digest: Some("9".repeat(64)),
            delivery_id: None,
        },
        1_796_979_999_000,
    )
    .unwrap();

    let grok_wh = serde_json::to_vec(&json!({
        "ref": "refs/heads/feature/grok",
        "before": "6".repeat(40),
        "after": grok_oid,
        "repository": { "full_name": "roachmaster/homelab" }
    }))
    .unwrap();
    let sig_grok = compute_hmac_sha256_header(GITHUB_WEBHOOK_HMAC, &grok_wh).unwrap();
    let (s_grok, _, _) = post_webhook(
        edge_addr,
        Some("55555555-2222-4333-8444-555555555555"),
        Some("push"),
        Some(&sig_grok),
        &grok_wh,
    );
    assert_eq!(s_grok, 202);

    let relay_session = forge_work::kernel::KernelOutboxAdapter::new(store.clone()).relay_session();
    let KernelStoreResponse::OutboxReserved(rows) = store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session,
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: 1_796_980_010_000,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.stream_name == GUARDIAN_STREAM));
    let subjects: BTreeSet<&str> = rows.iter().map(|r| r.subject.as_str()).collect();
    assert_eq!(
        subjects,
        BTreeSet::from([GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_RELEASE_EVALUATE_SUBJECT])
    );

    edge_srv.shutdown();
    runner_stop.store(true, Ordering::SeqCst);
    let _ = edge_thread.join();
    let _ = runner_thread.join();
}
