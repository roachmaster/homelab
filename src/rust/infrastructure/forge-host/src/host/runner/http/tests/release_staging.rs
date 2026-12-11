//! Loopback HTTP front-door tests for `release.service.restart_request@1` and
//! `release.artifact.fetch@1` over `POST /forge/v1/dispatch`.

use super::super::{
    find, load_artifact_fetch_token, load_service_stager_token, serve_with_scoped_credentials,
    ReleaseArtifactFetchIngress, ServiceStagerIngress, Services, CANONICAL_DISPATCH, DISPATCH_PATH,
};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, ORCHESTRATOR_STREAM,
};
use forge_work::kernel::{
    ArtifactBlob, KernelOutboxAdapter, MemoryKernelStore, VisibilityBoundary,
};
use forge_work::release_staging::{
    decode_base64, restart_request_id, ArtifactFetchError, ReleaseFileLookup,
    ARTIFACT_FETCH_DESTINATION, RESTART_REQUEST_DESTINATION,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const OPERATOR_TOKEN: &str = "11111111111111111111111111111111";
const STAGER_TOKEN: &str = "66666666666666666666666666666666";
const MAC_FETCH_TOKEN: &str = "77777777777777777777777777777777";

fn sha256_hex(bytes: &[u8]) -> String {
    ArtifactBlob::from_bytes("application/octet-stream", bytes.to_vec())
        .unwrap()
        .sha256
}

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

fn dispatch_req(
    port: u16,
    method: &str,
    path: &str,
    token: &str,
    dest: &str,
    req_id: &str,
    body: &Value,
) -> (u16, String, Value) {
    let payload = body.to_string();
    let raw = format!(
        "{method} {path} HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Authorization: Bearer {token}\r\n\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Forge-Envelope-Version: 1\r\n\
         Forge-Contract-Version: 1\r\n\
         Forge-Destination: {dest}\r\n\
         Forge-Request-Id: {req_id}\r\n\
         Connection: close\r\n\r\n\
         {payload}",
        payload.len()
    );
    send_raw(port, &raw)
}

struct MemoryReader {
    files: Mutex<BTreeMap<(String, String), Vec<u8>>>,
}

impl IoClient for MemoryReader {
    type Request = ReleaseFileLookup;
    type Response = Vec<u8>;
    type Error = ArtifactFetchError;

    fn execute(&self, req: ReleaseFileLookup) -> Result<Vec<u8>, ArtifactFetchError> {
        self.files
            .lock()
            .unwrap()
            .get(&(req.version.clone(), req.relative_path.clone()))
            .cloned()
            .ok_or_else(|| ArtifactFetchError::NotFound(req.relative_path))
    }
}

struct CaptureBroker(Arc<Mutex<Vec<DeliveryEvent>>>);

impl IoClient for CaptureBroker {
    type Request = DeliveryEvent;
    type Response = PublishReceipt;
    type Error = DeliveryError;

    fn execute(&self, event: DeliveryEvent) -> Result<PublishReceipt, DeliveryError> {
        let mut list = self.0.lock().unwrap();
        list.push(event);
        Ok(PublishReceipt {
            stream: ORCHESTRATOR_STREAM.into(),
            sequence: list.len() as u64,
        })
    }
}

#[test]
fn front_door_enforces_restart_request_and_mac_mini_artifact_fetch_contracts() {
    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let bin_bytes = b"mac-mini-verified-binary-payload-for-chunk-stream".to_vec();
    let manifest_bytes = serde_json::to_vec(&json!({
        "version": "000148-ee58a139",
        "promotion_seq": 148,
        "commit": "e".repeat(40),
        "artifacts": {
            "bin/forge-portal": sha256_hex(&bin_bytes),
            "abi/abi.json": sha256_hex(b"{}"),
        },
        "roles": {
            "portal": ["abi/abi.json", "bin/forge-portal"],
        }
    }))
    .unwrap();
    let manifest_sha = sha256_hex(&manifest_bytes);

    let reader = Arc::new(MemoryReader {
        files: Mutex::new(BTreeMap::from([
            (
                ("000148-ee58a139".into(), "manifest.json".into()),
                manifest_bytes,
            ),
            (
                ("000148-ee58a139".into(), "bin/forge-portal".into()),
                bin_bytes.clone(),
            ),
        ])),
    });

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let ready = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: Some(ServiceStagerIngress::with_store(
            Arc::new(store.clone()),
            "mission-control".into(),
            STAGER_TOKEN.into(),
        )),
        artifact_fetch: Some(ReleaseArtifactFetchIngress::with_reader(
            reader.clone(),
            MAC_FETCH_TOKEN.into(),
        )),
        github_observer: None,
        workspace: forge_postgres::PgConfig::new("mission-control"),
        work: None,
        usage: None,
        drive_packets: None,
    });
    let stop_srv = Arc::clone(&stop);
    let handle = std::thread::spawn(move || {
        serve_with_scoped_credentials(
            listener,
            services,
            Arc::new(OPERATOR_TOKEN.into()),
            None,
            None,
            None,
            ready,
            stop_srv,
        );
    });

    // 1. Wrong bearer token rejected with 403.
    let req_id = restart_request_id("portal", "000148-ee58a139");
    let restart_body = json!({
        "service_role": "portal",
        "namespace": "mission-control",
        "deployment": "forge-portal",
        "from_version": "000147-11111111",
        "target_version": "000148-ee58a139",
        "abi_epoch": 12,
        "staged_manifest_sha256": manifest_sha,
    });
    let (status, _, _) = dispatch_req(
        port,
        "POST",
        CANONICAL_DISPATCH,
        OPERATOR_TOKEN,
        RESTART_REQUEST_DESTINATION,
        &req_id,
        &restart_body,
    );
    assert_eq!(status, 403);

    // 2. Non-canonical path rejected with 404, non-POST rejected with 405 + Allow: POST.
    let (status, _, _) = dispatch_req(
        port,
        "POST",
        DISPATCH_PATH,
        STAGER_TOKEN,
        RESTART_REQUEST_DESTINATION,
        &req_id,
        &restart_body,
    );
    assert_eq!(status, 404);
    let (status, head, _) = dispatch_req(
        port,
        "GET",
        CANONICAL_DISPATCH,
        STAGER_TOKEN,
        RESTART_REQUEST_DESTINATION,
        &req_id,
        &restart_body,
    );
    assert_eq!(status, 405);
    assert!(head.contains("Allow: POST"));

    // 3. Valid restart request returns 202 and replays idempotently; outbox emits FORGE_ORCHESTRATOR.
    let (status, _, first) = dispatch_req(
        port,
        "POST",
        CANONICAL_DISPATCH,
        STAGER_TOKEN,
        RESTART_REQUEST_DESTINATION,
        &req_id,
        &restart_body,
    );
    assert_eq!(status, 202);
    let (status2, _, replay) = dispatch_req(
        port,
        "POST",
        CANONICAL_DISPATCH,
        STAGER_TOKEN,
        RESTART_REQUEST_DESTINATION,
        &req_id,
        &restart_body,
    );
    assert_eq!(status2, 202);
    assert_eq!(first["event_id"], replay["event_id"]);

    let broker_events = Arc::new(Mutex::new(Vec::new()));
    let relay = OutboxRelay::new(
        KernelOutboxAdapter::new(store),
        CaptureBroker(Arc::clone(&broker_events)),
    );
    assert_eq!(relay.run_once(16).unwrap(), 1);
    let events = broker_events.lock().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].stream(), ORCHESTRATOR_STREAM);
    assert_eq!(events[0].subject(), "forge.orchestrator.restart.portal");
    assert!(matches!(
        events[0].kind,
        DeliveryKind::ServiceRestartRequest(_)
    ));

    // 4. Streaming mac-mini release.artifact.fetch@1 chunks reassembles exact verified bytes.
    let mut reassembled = Vec::new();
    let mut offset = 0u64;
    loop {
        let fetch_body = json!({
            "version": "000148-ee58a139",
            "role": "portal",
            "artifact_path": "bin/forge-portal",
            "manifest_sha256": manifest_sha,
            "offset": offset,
            "max_bytes": 16,
        });
        let (status, _, chunk) = dispatch_req(
            port,
            "POST",
            CANONICAL_DISPATCH,
            MAC_FETCH_TOKEN,
            ARTIFACT_FETCH_DESTINATION,
            &format!("fetch-{offset}"),
            &fetch_body,
        );
        assert_eq!(status, 200);
        let decoded = decode_base64(chunk["data_base64"].as_str().unwrap()).unwrap();
        assert_eq!(
            sha256_hex(&decoded),
            chunk["chunk_sha256"].as_str().unwrap()
        );
        reassembled.extend_from_slice(&decoded);
        offset += decoded.len() as u64;
        if chunk["eof"].as_bool().unwrap() {
            break;
        }
    }
    assert_eq!(reassembled, bin_bytes);

    // 5. Tampered global file fails with 409 integrity_mismatch.
    reader.files.lock().unwrap().insert(
        ("000148-ee58a139".into(), "bin/forge-portal".into()),
        b"tampered".to_vec(),
    );
    let (status, _, err_body) = dispatch_req(
        port,
        "POST",
        CANONICAL_DISPATCH,
        MAC_FETCH_TOKEN,
        ARTIFACT_FETCH_DESTINATION,
        "fetch-tamper",
        &json!({
            "version": "000148-ee58a139",
            "role": "portal",
            "artifact_path": "bin/forge-portal",
            "manifest_sha256": manifest_sha,
            "offset": 0,
            "max_bytes": 64,
        }),
    );
    assert_eq!(status, 409);
    assert_eq!(err_body["error"], "integrity_mismatch");

    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
}

#[test]
fn scoped_stager_and_fetch_token_loaders_reject_token_collision() {
    let dir = std::env::temp_dir().join(format!("forge-stager-creds-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("service-stager.token"), STAGER_TOKEN).unwrap();
    std::fs::write(dir.join("mac-node-artifact-fetch.token"), MAC_FETCH_TOKEN).unwrap();
    let env = HashMap::from([(
        "CREDENTIALS_DIRECTORY".to_string(),
        dir.to_string_lossy().to_string(),
    )]);

    assert_eq!(
        load_service_stager_token(&env, &[Some(OPERATOR_TOKEN)]).unwrap(),
        Some(STAGER_TOKEN.into())
    );
    assert!(load_service_stager_token(&env, &[Some(STAGER_TOKEN)]).is_err());
    assert_eq!(
        load_artifact_fetch_token(&env, &[Some(OPERATOR_TOKEN), Some(STAGER_TOKEN)]).unwrap(),
        Some(MAC_FETCH_TOKEN.into())
    );
    assert!(load_artifact_fetch_token(&env, &[Some(MAC_FETCH_TOKEN)]).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}
