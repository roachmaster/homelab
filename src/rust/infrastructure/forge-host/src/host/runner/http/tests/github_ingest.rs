//! Loopback HTTP front-door integration tests for `git.github.event.ingest@1`:
//! canonical `/forge/v1/dispatch` enforcement, `405` + `Allow: POST`, distinct
//! observer credentials, HMAC-SHA256 verification (unsigned & wrong-HMAC
//! rejection before kernel store), variant agreement, and end-to-end
//! `GitHubObserver` ETag polling + kernel outbox deduplication.

use super::super::{
    find, load_github_ingress_credentials, load_github_observer_credentials,
    serve_with_scoped_credentials, GitHubObserverIngress, Services, CANONICAL_DISPATCH,
    DISPATCH_PATH,
};
use forge_core::io_client::IoClient;
use forge_work::branch_publish::{
    record_branch_published, BranchPublishRecordInput, SOURCE_WORKSPACE_PUBLISH,
};
use forge_work::event_delivery::{
    GUARDIAN_MAIN_EVALUATE_SUBJECT, GUARDIAN_RC_EVALUATE_SUBJECT, GUARDIAN_STREAM,
};
use forge_work::github_ingress::{
    compute_hmac_sha256_header, FrontDoorRequest, FrontDoorResponse, GitHubApiRequest,
    GitHubApiResponse, GitHubIngestService, GitHubObserver, GitHubObserverConfig,
    GITHUB_EVENT_INGEST_DESTINATION, GITHUB_EVENT_INGEST_KIND, SIGNATURE_HEADER,
};
use forge_work::kernel::{
    KernelStoreRequest, KernelStoreResponse, MemoryKernelStore, VisibilityBoundary,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const OPERATOR_TOKEN: &str = "11111111111111111111111111111111";
const OBSERVER_TOKEN: &str = "55555555555555555555555555555555";
const OBSERVER_HMAC: &[u8] = b"slice3-observer-hmac-secret-key-01";

fn send_raw(port: u16, raw: &str) -> (u16, String, Value) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw.as_bytes()).unwrap();
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf).unwrap();
    let sep = find(&buf, b"\r\n\r\n").expect("HTTP separator");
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
    let parsed: Value = serde_json::from_slice(&buf[sep + 4..]).unwrap();
    (status, head, parsed)
}

fn post_github_ingest(
    port: u16,
    method: &str,
    path: &str,
    token: &str,
    req_id: &str,
    body: &Value,
    signature: Option<&str>,
) -> (u16, String, Value) {
    let payload = body.to_string();
    let sig_header = signature
        .map(|s| format!("{SIGNATURE_HEADER}: {s}\r\n"))
        .unwrap_or_default();
    let raw = format!(
        "{method} {path} HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Forge-Envelope-Version: 1\r\n\
         Forge-Contract-Version: 1\r\n\
         Forge-Destination: {GITHUB_EVENT_INGEST_DESTINATION}\r\n\
         Forge-Request-Id: {req_id}\r\n\
         {sig_header}\
         Connection: close\r\n\r\n\
         {payload}",
        payload.len()
    );
    send_raw(port, &raw)
}

fn sample_ingest_body(req_id: &str, ref_name: &str, before: &str, after: &str) -> Value {
    json!({
        "kind": GITHUB_EVENT_INGEST_KIND,
        "request_id": req_id,
        "delivery_id": format!("etag-{req_id}"),
        "project_alias": "homelab",
        "repository": "roachmaster/homelab",
        "ref_name": ref_name,
        "before_oid": before,
        "after_oid": after,
        "source": "etag_poll",
        "etag": "\"etag-42\""
    })
}

struct LoopbackFrontDoorClient {
    port: u16,
}

impl IoClient for LoopbackFrontDoorClient {
    type Request = FrontDoorRequest;
    type Response = FrontDoorResponse;
    type Error = String;

    fn execute(&self, request: FrontDoorRequest) -> Result<FrontDoorResponse, String> {
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n",
            request.method,
            request.path,
            request.body.len()
        );
        for (k, v) in &request.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).map_err(|e| e.to_string())?;
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .map_err(|e| e.to_string())?;
        stream
            .write_all(head.as_bytes())
            .and_then(|_| stream.write_all(&request.body))
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        let sep = find(&buf, b"\r\n\r\n").ok_or("missing HTTP header separator")?;
        let status: u16 = std::str::from_utf8(&buf[..sep])
            .map_err(|e| e.to_string())?
            .lines()
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .and_then(|code| code.parse().ok())
            .ok_or("invalid HTTP status")?;
        Ok(FrontDoorResponse {
            status,
            body: buf[sep + 4..].to_vec(),
        })
    }
}

struct ScriptedGitHubApi {
    replies: Mutex<VecDeque<GitHubApiResponse>>,
}

impl IoClient for ScriptedGitHubApi {
    type Request = GitHubApiRequest;
    type Response = GitHubApiResponse;
    type Error = String;

    fn execute(&self, _req: GitHubApiRequest) -> Result<GitHubApiResponse, String> {
        Ok(self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(GitHubApiResponse::NotModified))
    }
}

#[test]
fn load_github_observer_credentials_enforces_paired_secret_and_no_token_collision() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("forge-gh-obs-cred-{nanos}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut env = HashMap::new();
    env.insert("CREDENTIALS_DIRECTORY".into(), dir.display().to_string());

    // Neither file -> None
    assert_eq!(
        load_github_observer_credentials(&env, &[Some(OPERATOR_TOKEN)]).unwrap(),
        None
    );

    // Token without HMAC -> fail closed
    std::fs::write(dir.join("github-observer.token"), OBSERVER_TOKEN).unwrap();
    assert!(load_github_observer_credentials(&env, &[Some(OPERATOR_TOKEN)]).is_err());

    // Colliding token with operator -> fail closed
    std::fs::write(dir.join("github-observer.token"), OPERATOR_TOKEN).unwrap();
    std::fs::write(dir.join("github-observer.hmac"), OBSERVER_HMAC).unwrap();
    assert!(load_github_observer_credentials(&env, &[Some(OPERATOR_TOKEN)]).is_err());

    // Valid distinct token + HMAC -> Ok(Some)
    std::fs::write(
        dir.join("github-observer.token"),
        format!("{OBSERVER_TOKEN}\n"),
    )
    .unwrap();
    let loaded = load_github_observer_credentials(&env, &[Some(OPERATOR_TOKEN)])
        .unwrap()
        .unwrap();
    assert_eq!(loaded.0, OBSERVER_TOKEN);
    assert_eq!(loaded.1, OBSERVER_HMAC);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn github_event_ingest_enforces_front_door_contract_hmac_and_deduplicates_with_internal_publish() {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let service = Arc::new(
        GitHubIngestService::with_clock(
            "mission-control",
            BTreeSet::from(["homelab".into()]),
            BTreeSet::from(["roachmaster/homelab".into()]),
            store.clone(),
            Arc::new(|| 1_796_960_000_000),
        )
        .unwrap(),
    );
    let ingress =
        GitHubObserverIngress::with_service(service, OBSERVER_TOKEN.into(), OBSERVER_HMAC.to_vec());

    let mut workspace = forge_postgres::PgConfig::new("mission-control");
    workspace.host = "/nonexistent/runner-github-ingest-test".into();
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: Some(ingress),
        defect_dlq: None,
        rc_smoke: None,
        workspace,
        work: None,
        usage: None,
        drive_packets: None,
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
            None,
            None,
            None,
            Arc::new(AtomicBool::new(true)),
            srv_stop,
        );
    });

    let body = sample_ingest_body(
        "req-gh-1",
        "refs/heads/main",
        &"1".repeat(40),
        &"2".repeat(40),
    );
    let raw_bytes = body.to_string().into_bytes();
    let good_sig = compute_hmac_sha256_header(OBSERVER_HMAC, &raw_bytes).unwrap();
    let wrong_sig = compute_hmac_sha256_header(b"wrong-hmac-secret-key-99", &raw_bytes).unwrap();

    // 1. Unsigned emission is rejected (403 invalid_signature).
    let (s_unsigned, _, b_unsigned) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OBSERVER_TOKEN,
        "req-gh-1",
        &body,
        None,
    );
    assert_eq!(s_unsigned, 403, "{b_unsigned}");
    assert_eq!(b_unsigned["event"]["code"], "invalid_signature");

    // 2. Wrong-HMAC emission is rejected (403 invalid_signature).
    let (s_wrong, _, b_wrong) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OBSERVER_TOKEN,
        "req-gh-1",
        &body,
        Some(&wrong_sig),
    );
    assert_eq!(s_wrong, 403, "{b_wrong}");
    assert_eq!(b_wrong["event"]["code"], "invalid_signature");

    // 3. Wrong bearer token (e.g. operator token) is denied (403).
    let (s_tok, _, _) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OPERATOR_TOKEN,
        "req-gh-1",
        &body,
        Some(&good_sig),
    );
    assert_eq!(s_tok, 403);

    // 4. Non-canonical path (/v1/dispatch or resource-per-task path) is 404.
    let (s_legacy, _, _) = post_github_ingest(
        port,
        "POST",
        DISPATCH_PATH,
        OBSERVER_TOKEN,
        "req-gh-1",
        &body,
        Some(&good_sig),
    );
    assert_eq!(s_legacy, 404);
    let (s_rest, _, _) = post_github_ingest(
        port,
        "POST",
        "/webhooks/github",
        OBSERVER_TOKEN,
        "req-gh-1",
        &body,
        Some(&good_sig),
    );
    assert_eq!(s_rest, 404);

    // 5. Non-POST HTTP method on /forge/v1/dispatch returns 405 + Allow: POST.
    let (s_get, head_get, _) = post_github_ingest(
        port,
        "GET",
        CANONICAL_DISPATCH,
        OBSERVER_TOKEN,
        "req-gh-1",
        &body,
        Some(&good_sig),
    );
    assert_eq!(s_get, 405);
    assert!(head_get.contains("Allow: POST"), "{head_get}");

    // 6. Variant mismatch (wrong kind in body) returns 400.
    let mut bad_kind = body.clone();
    bad_kind["kind"] = json!("wrong_kind");
    let bad_kind_sig =
        compute_hmac_sha256_header(OBSERVER_HMAC, bad_kind.to_string().as_bytes()).unwrap();
    let (s_var, _, _) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OBSERVER_TOKEN,
        "req-gh-1",
        &bad_kind,
        Some(&bad_kind_sig),
    );
    assert_eq!(s_var, 400);

    // Zero kernel outbox rows should have been written by any rejected request!
    let relay_session = forge_work::kernel::KernelOutboxAdapter::new(store.clone()).relay_session();
    let KernelStoreResponse::OutboxReserved(empty) = store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session,
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: 1_796_960_001_000,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert!(
        empty.is_empty(),
        "rejected ingress requests must produce zero kernel outbox rows"
    );

    // 7. Pre-record an internal workspace publish for feature/agy @ aaaa...
    let agy_oid = "a".repeat(40);
    record_branch_published(
        &store,
        "mission-control",
        BranchPublishRecordInput {
            project_alias: "homelab".into(),
            repository: "roachmaster/homelab".into(),
            ref_name: "refs/heads/feature/agy".into(),
            before_oid: "1".repeat(40),
            after_oid: agy_oid.clone(),
            source: SOURCE_WORKSPACE_PUBLISH.into(),
            agent: Some("agy".into()),
            actor_id: "forge-ws-agy".into(),
            tree_sha: Some("b".repeat(40)),
            verification_digest: Some("c".repeat(64)),
            delivery_id: None,
        },
        1_796_959_999_000,
    )
    .unwrap();

    // 8. Drive real GitHubObserver over loopback HTTP against the front door:
    //    Poll 1 (200 OK with main + feature/agy) emits 2 HMAC-signed dispatches (both 202),
    //    Poll 2 (304 Not Modified) emits 0.
    let github_api = ScriptedGitHubApi {
        replies: Mutex::new(VecDeque::from([
            GitHubApiResponse::Refs {
                etag: Some("\"etag-loopback-1\"".into()),
                refs: BTreeMap::from([
                    ("refs/heads/feature/agy".into(), agy_oid),
                    ("refs/heads/main".into(), "2".repeat(40)),
                ]),
            },
            GitHubApiResponse::NotModified,
        ])),
    };
    let mut observer = GitHubObserver::new(
        GitHubObserverConfig {
            repository: "roachmaster/homelab".into(),
            project_alias: "homelab".into(),
            bearer_token: OBSERVER_TOKEN.into(),
            hmac_secret: OBSERVER_HMAC.to_vec(),
            emit_initial_baseline: true,
        },
        github_api,
        LoopbackFrontDoorClient { port },
    )
    .unwrap();

    let p1 = observer.poll_once().unwrap();
    assert_eq!(p1.emitted, 2);
    let p2 = observer.poll_once().unwrap();
    assert!(p2.not_modified);
    assert_eq!(p2.emitted, 0);

    // Total kernel outbox rows: 2 (internal agy deduplicated with observer echo + new main).
    let relay_session_2 =
        forge_work::kernel::KernelOutboxAdapter::new(store.clone()).relay_session();
    let KernelStoreResponse::OutboxReserved(rows) = store
        .execute(KernelStoreRequest::ReserveOutbox {
            relay_session: relay_session_2,
            limit: 16,
            lease_ttl_secs: 30,
            now_unix_ms: 1_796_960_010_000,
        })
        .unwrap()
    else {
        panic!("expected OutboxReserved");
    };
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.stream_name == GUARDIAN_STREAM));
    assert!(rows
        .iter()
        .any(|r| r.subject == GUARDIAN_MAIN_EVALUATE_SUBJECT));
    assert!(rows
        .iter()
        .any(|r| r.subject == GUARDIAN_RC_EVALUATE_SUBJECT));

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
}

#[test]
fn independent_observer_and_edge_ingress_callers_cannot_substitute_paired_hmac_secrets() {
    const EDGE_TOKEN: &str = "66666666666666666666666666666666";
    const EDGE_HMAC: &[u8] = b"edge-ingress-hmac-secret-key-0002";

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("forge-gh-dual-cred-{nanos}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut env = HashMap::new();
    env.insert("CREDENTIALS_DIRECTORY".into(), dir.display().to_string());

    std::fs::write(dir.join("github-observer.token"), OBSERVER_TOKEN).unwrap();
    std::fs::write(dir.join("github-observer.hmac"), OBSERVER_HMAC).unwrap();
    std::fs::write(dir.join("github-ingress.token"), OBSERVER_TOKEN).unwrap();
    std::fs::write(dir.join("github-ingress.hmac"), EDGE_HMAC).unwrap();

    // Colliding github-ingress.token with github-observer.token fails closed.
    let obs = load_github_observer_credentials(&env, &[Some(OPERATOR_TOKEN)])
        .unwrap()
        .unwrap();
    assert!(
        load_github_ingress_credentials(&env, &[Some(OPERATOR_TOKEN), Some(obs.0.as_str())])
            .is_err()
    );

    std::fs::write(dir.join("github-ingress.token"), EDGE_TOKEN).unwrap();
    let edge = load_github_ingress_credentials(&env, &[Some(OPERATOR_TOKEN), Some(obs.0.as_str())])
        .unwrap()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let service = Arc::new(
        GitHubIngestService::with_clock(
            "mission-control",
            BTreeSet::from(["homelab".into()]),
            BTreeSet::from(["roachmaster/homelab".into()]),
            store,
            Arc::new(|| 1_796_970_000_000),
        )
        .unwrap(),
    );
    let ingress = GitHubObserverIngress::with_service_callers(service, vec![obs, edge]);
    let mut workspace = forge_postgres::PgConfig::new("mission-control");
    workspace.host = "/nonexistent/runner-dual-caller-test".into();
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: None,
        artifact_fetch: None,
        github_observer: Some(ingress),
        defect_dlq: None,
        rc_smoke: None,
        workspace,
        work: None,
        usage: None,
        drive_packets: None,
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
            None,
            None,
            None,
            Arc::new(AtomicBool::new(true)),
            srv_stop,
        );
    });

    let body = sample_ingest_body(
        "req-cross-1",
        "refs/heads/main",
        &"1".repeat(40),
        &"3".repeat(40),
    );
    let raw = body.to_string().into_bytes();
    let obs_sig = compute_hmac_sha256_header(OBSERVER_HMAC, &raw).unwrap();
    let edge_sig = compute_hmac_sha256_header(EDGE_HMAC, &raw).unwrap();

    // Cross-signing (edge bearer token + observer HMAC, or observer bearer token + edge HMAC) -> 403!
    let (s_cross_1, _, _) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        EDGE_TOKEN,
        "req-cross-1",
        &body,
        Some(&obs_sig),
    );
    assert_eq!(s_cross_1, 403);
    let (s_cross_2, _, _) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OBSERVER_TOKEN,
        "req-cross-1",
        &body,
        Some(&edge_sig),
    );
    assert_eq!(s_cross_2, 403);

    // Paired edge bearer token + edge HMAC succeeds (202).
    let (s_ok, _, _) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        EDGE_TOKEN,
        "req-cross-1",
        &body,
        Some(&edge_sig),
    );
    assert_eq!(s_ok, 202);

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
}

#[test]
fn q17_slice4_github_ingest_and_release_publish_cover_builders_and_error_branches() {
    use super::super::ReleasePublisher;

    let mut pg = forge_postgres::PgConfig::new("mission-control");
    pg.host = "/nonexistent/gh-pub-s4".into();

    // 1. GitHubObserverIngress::for_postgres & for_postgres_callers empty-callers rejection
    assert!(GitHubObserverIngress::for_postgres_callers(
        pg.clone(),
        BTreeSet::from(["homelab".into()]),
        BTreeSet::from(["roachmaster/homelab".into()]),
        Vec::new(),
    )
    .is_err());
    let pg_ingress = GitHubObserverIngress::for_postgres(
        pg.clone(),
        BTreeSet::from(["homelab".into()]),
        BTreeSet::from(["roachmaster/homelab".into()]),
        OBSERVER_TOKEN.into(),
        OBSERVER_HMAC.to_vec(),
    )
    .unwrap();

    const PUB_TOKEN: &str = "44444444444444444444444444444444";
    let services = Arc::new(Services {
        release_publisher: Some(ReleasePublisher::new(pg.clone(), PUB_TOKEN.into())),
        service_stager: None,
        artifact_fetch: None,
        github_observer: Some(pg_ingress),
        defect_dlq: None,
        rc_smoke: None,
        workspace: pg,
        work: None,
        usage: None,
        drive_packets: None,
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
            None,
            None,
            None,
            Arc::new(AtomicBool::new(true)),
            srv_stop,
        );
    });

    // GitHub ingest dispatch error paths: bad headers, bad content-type, invalid JSON, decode error
    let (s, _, b) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {OBSERVER_TOKEN}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {GITHUB_EVENT_INGEST_DESTINATION}\r\nForge-Request-Id: gh-e1\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");
    let bad_json_raw = b"{not-json";
    let bad_json_sig = compute_hmac_sha256_header(OBSERVER_HMAC, bad_json_raw).unwrap();
    let (s, _, b) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {OBSERVER_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {GITHUB_EVENT_INGEST_DESTINATION}\r\nForge-Request-Id: gh-e2\r\n{SIGNATURE_HEADER}: {bad_json_sig}\r\nConnection: close\r\n\r\n{{not-json",
            bad_json_raw.len()
        ),
    );
    assert_eq!(s, 400, "{b}");
    let bad_decode = json!({"kind": GITHUB_EVENT_INGEST_KIND});
    let bad_decode_sig =
        compute_hmac_sha256_header(OBSERVER_HMAC, bad_decode.to_string().as_bytes()).unwrap();
    let (s, _, b) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OBSERVER_TOKEN,
        "gh-e3",
        &bad_decode,
        Some(&bad_decode_sig),
    );
    assert_eq!(s, 400, "{b}");
    // Valid GitHub ingest against unreachable PG -> 503
    let ok_body = sample_ingest_body("gh-e4", "refs/heads/main", &"1".repeat(40), &"2".repeat(40));
    let ok_sig =
        compute_hmac_sha256_header(OBSERVER_HMAC, ok_body.to_string().as_bytes()).unwrap();
    let (s, _, b) = post_github_ingest(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OBSERVER_TOKEN,
        "gh-e4",
        &ok_body,
        Some(&ok_sig),
    );
    assert_eq!(s, 503, "{b}");

    // ReleasePublisher HTTP dispatch paths: wrong bearer 403, wrong method 404, bad envelope 400, missing req_id 400, bad body 400
    let pub_dest = forge_work::release_publication::DESTINATION;
    let (s, _, b) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer wrong-token\r\nForge-Destination: {pub_dest}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(s, 403, "{b}");
    let (s, _, b) = send_raw(
        port,
        &format!(
            "GET {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {PUB_TOKEN}\r\nForge-Destination: {pub_dest}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(s, 404, "{b}");
    let (s, _, b) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {PUB_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 2\r\nForge-Contract-Version: 1\r\nForge-Destination: {pub_dest}\r\nForge-Request-Id: p1\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");
    let (s, _, b) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {PUB_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {pub_dest}\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");
    let (s, _, b) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {PUB_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {pub_dest}\r\nForge-Request-Id: p2\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400, "{b}");

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
}
