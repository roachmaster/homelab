//! Loopback HTTP front-door tests for `release.service.restart_request@1` and
//! `release.artifact.fetch@1` over `POST /forge/v1/dispatch`.

use super::super::{
    find, load_artifact_fetch_role_tokens, load_service_stager_token,
    serve_with_scoped_credentials, GlobalReleaseDirReader, ReleaseArtifactFetchIngress,
    ServiceStagerIngress, Services, CANONICAL_DISPATCH, DISPATCH_PATH,
};
use forge_core::io_client::IoClient;
use forge_work::event_delivery::{
    DeliveryError, DeliveryEvent, DeliveryKind, OutboxRelay, PublishReceipt, ORCHESTRATOR_STREAM,
};
use forge_work::kernel::{
    ArtifactBlob, KernelOutboxAdapter, MemoryKernelStore, VisibilityBoundary,
};
use forge_work::release_staging::{
    decode_base64, restart_request_id, ArtifactFetchError, ReleaseFileLookup, ReleaseFileSlice,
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
const MAC_PORTAL_FETCH_TOKEN: &str = "77777777777777777777777777777777";
const MAC_PG_PROXY_FETCH_TOKEN: &str = "88888888888888888888888888888888";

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
fn front_door_enforces_restart_request_and_role_bound_bounded_artifact_fetch() {
    let root = std::env::temp_dir().join(format!("forge-http-fetch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let global_root = root.join("global-release");
    let web_root = root.join("global-release-web");
    let ver = "000148-ee58a139";
    let rel_dir = global_root.join("releases").join(ver);
    let web_rel_dir = web_root.join("releases").join(ver).join("web/portal");
    std::fs::create_dir_all(rel_dir.join("bin")).unwrap();
    std::fs::create_dir_all(rel_dir.join("abi")).unwrap();
    std::fs::create_dir_all(&web_rel_dir).unwrap();

    // 2 MiB portal binary so 64 KiB chunks require 32 fetches; verify single streaming hash pass.
    let bin_bytes: Vec<u8> = (0..(2 * 1024 * 1024))
        .map(|i| ((i * 31 + 7) & 0xff) as u8)
        .collect();
    let pg_proxy_bytes = b"pg-proxy-secret-binary-slice".to_vec();
    let web_wasm_bytes = b"\x00asm-portal-web-slice-served-via-companion-web-root".to_vec();

    std::fs::write(rel_dir.join("bin/forge-portal"), &bin_bytes).unwrap();
    std::fs::write(rel_dir.join("bin/forge-pg-proxy"), &pg_proxy_bytes).unwrap();
    std::fs::write(rel_dir.join("abi/abi.json"), b"{}").unwrap();
    std::fs::write(web_rel_dir.join("app.wasm"), &web_wasm_bytes).unwrap();

    // Create a DANGLING absolute symlink at `<global_root>/releases/<ver>/web` pointing to a
    // nonexistent publisher pod path to prove `web_root` removes the absolute-symlink dependency.
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        "/nonexistent-publisher-web-mount/releases/000148-ee58a139/web",
        rel_dir.join("web"),
    )
    .unwrap();

    let manifest_bytes = serde_json::to_vec(&json!({
        "version": ver,
        "promotion_seq": 148,
        "commit": "e".repeat(40),
        "artifacts": {
            "bin/forge-portal": sha256_hex(&bin_bytes),
            "bin/forge-pg-proxy": sha256_hex(&pg_proxy_bytes),
            "web/portal/app.wasm": sha256_hex(&web_wasm_bytes),
            "abi/abi.json": sha256_hex(b"{}"),
        },
        "roles": {
            "portal": ["abi/abi.json", "bin/forge-portal", "web/portal/app.wasm"],
            "pg-proxy": ["abi/abi.json", "bin/forge-pg-proxy"],
        }
    }))
    .unwrap();
    std::fs::write(rel_dir.join("manifest.json"), &manifest_bytes).unwrap();
    let manifest_sha = sha256_hex(&manifest_bytes);

    let dir_reader = Arc::new(GlobalReleaseDirReader::with_web_root(
        global_root.clone(),
        Some(web_root.clone()),
    ));
    let reader_port: Arc<
        dyn IoClient<
                Request = ReleaseFileLookup,
                Response = ReleaseFileSlice,
                Error = ArtifactFetchError,
            > + Send
            + Sync,
    > = dir_reader.clone();

    let store = MemoryKernelStore::new("mission-control", VisibilityBoundary::Internal);
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let ready = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    let role_tokens = BTreeMap::from([
        ("portal".to_string(), MAC_PORTAL_FETCH_TOKEN.to_string()),
        ("pg-proxy".to_string(), MAC_PG_PROXY_FETCH_TOKEN.to_string()),
    ]);
    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: Some(ServiceStagerIngress::with_store(
            Arc::new(store.clone()),
            "mission-control".into(),
            STAGER_TOKEN.into(),
        )),
        artifact_fetch: Some(
            ReleaseArtifactFetchIngress::with_reader_roles(reader_port, role_tokens).unwrap(),
        ),
        github_observer: None,
        defect_dlq: None,
        rc_smoke: None,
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
    let req_id = restart_request_id("portal", ver);
    let restart_body = json!({
        "service_role": "portal",
        "namespace": "mission-control",
        "deployment": "forge-portal",
        "from_version": "000147-11111111",
        "target_version": ver,
        "promotion_seq": 148,
        "abi_epoch": 12,
        "staged_manifest_sha256": manifest_sha,
        "coupled_roles": [["portal", "source-agent"]],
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
    match &events[0].kind {
        DeliveryKind::ServiceRestartRequest(ev) => {
            assert_eq!(ev.promotion_seq, 148);
            assert_eq!(
                ev.coupled_roles,
                vec![vec!["portal".to_string(), "source-agent".to_string()]]
            );
        }
        other => panic!("unexpected event kind: {other:?}"),
    }

    // 4. Role-bound token enforcement: portal token CANNOT fetch pg-proxy even with valid manifest digest!
    let (status, _, _) = dispatch_req(
        port,
        "POST",
        CANONICAL_DISPATCH,
        MAC_PORTAL_FETCH_TOKEN,
        ARTIFACT_FETCH_DESTINATION,
        "fetch-cross-role-forbidden",
        &json!({
            "version": ver,
            "role": "pg-proxy",
            "artifact_path": "bin/forge-pg-proxy",
            "manifest_sha256": manifest_sha,
            "offset": 0,
            "max_bytes": 64,
        }),
    );
    assert_eq!(status, 403);
    assert_eq!(dir_reader.hash_passes(), 0);

    // 5. Streaming 2 MiB portal binary in 64 KiB chunks reassembles exact bytes with ONE streaming hash pass.
    let mut reassembled = Vec::new();
    let mut offset = 0u64;
    let mut chunks = 0usize;
    loop {
        let fetch_body = json!({
            "version": ver,
            "role": "portal",
            "artifact_path": "bin/forge-portal",
            "manifest_sha256": manifest_sha,
            "offset": offset,
            "max_bytes": 64 * 1024,
        });
        let (status, _, chunk) = dispatch_req(
            port,
            "POST",
            CANONICAL_DISPATCH,
            MAC_PORTAL_FETCH_TOKEN,
            ARTIFACT_FETCH_DESTINATION,
            &format!("fetch-{offset}"),
            &fetch_body,
        );
        assert_eq!(status, 200);
        let decoded = decode_base64(chunk["data_base64"].as_str().unwrap()).unwrap();
        assert!(decoded.len() <= 64 * 1024);
        assert_eq!(
            sha256_hex(&decoded),
            chunk["chunk_sha256"].as_str().unwrap()
        );
        reassembled.extend_from_slice(&decoded);
        offset += decoded.len() as u64;
        chunks += 1;
        if chunk["eof"].as_bool().unwrap() {
            break;
        }
    }
    assert_eq!(chunks, 32);
    assert_eq!(reassembled, bin_bytes);
    assert_eq!(
        dir_reader.hash_passes(),
        1,
        "server must not rehash the full file on every chunk"
    );

    // 6. Portal web slice resolves via companion web_root, bypassing dangling absolute symlink.
    let (status, _, web_chunk) = dispatch_req(
        port,
        "POST",
        CANONICAL_DISPATCH,
        MAC_PORTAL_FETCH_TOKEN,
        ARTIFACT_FETCH_DESTINATION,
        "fetch-portal-web",
        &json!({
            "version": ver,
            "role": "portal",
            "artifact_path": "web/portal/app.wasm",
            "manifest_sha256": manifest_sha,
            "offset": 0,
            "max_bytes": 1024,
        }),
    );
    assert_eq!(status, 200);
    assert_eq!(
        decode_base64(web_chunk["data_base64"].as_str().unwrap()).unwrap(),
        web_wasm_bytes
    );

    // 7. Tampered global file on disk is detected and fails with 409 integrity_mismatch.
    std::fs::write(rel_dir.join("bin/forge-pg-proxy"), b"tampered-pg-proxy").unwrap();
    let (status, _, err_body) = dispatch_req(
        port,
        "POST",
        CANONICAL_DISPATCH,
        MAC_PG_PROXY_FETCH_TOKEN,
        ARTIFACT_FETCH_DESTINATION,
        "fetch-tamper",
        &json!({
            "version": ver,
            "role": "pg-proxy",
            "artifact_path": "bin/forge-pg-proxy",
            "manifest_sha256": manifest_sha,
            "offset": 0,
            "max_bytes": 64,
        }),
    );
    assert_eq!(status, 409);
    assert_eq!(err_body["error"], "integrity_mismatch");

    stop.store(true, Ordering::SeqCst);
    handle.join().unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn scoped_stager_and_role_bound_fetch_token_loaders_reject_collisions_and_unbound_files() {
    let dir = std::env::temp_dir().join(format!("forge-stager-creds-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("service-stager.token"), STAGER_TOKEN).unwrap();
    std::fs::write(
        dir.join("mac-node-artifact-fetch.portal.token"),
        MAC_PORTAL_FETCH_TOKEN,
    )
    .unwrap();
    std::fs::write(
        dir.join("mac-node-artifact-fetch.pg-proxy.token"),
        MAC_PG_PROXY_FETCH_TOKEN,
    )
    .unwrap();
    let env = HashMap::from([(
        "CREDENTIALS_DIRECTORY".to_string(),
        dir.to_string_lossy().to_string(),
    )]);

    assert_eq!(
        load_service_stager_token(&env, &[Some(OPERATOR_TOKEN)]).unwrap(),
        Some(STAGER_TOKEN.into())
    );
    assert!(load_service_stager_token(&env, &[Some(STAGER_TOKEN)]).is_err());

    let roles =
        load_artifact_fetch_role_tokens(&env, &[Some(OPERATOR_TOKEN), Some(STAGER_TOKEN)]).unwrap();
    assert_eq!(
        roles,
        BTreeMap::from([
            ("portal".to_string(), MAC_PORTAL_FETCH_TOKEN.to_string()),
            ("pg-proxy".to_string(), MAC_PG_PROXY_FETCH_TOKEN.to_string()),
        ])
    );

    // Collision with a reserved token fails closed.
    assert!(load_artifact_fetch_role_tokens(&env, &[Some(MAC_PORTAL_FETCH_TOKEN)]).is_err());

    // Duplicate token across two roles fails closed.
    std::fs::write(
        dir.join("mac-node-artifact-fetch.pg-proxy.token"),
        MAC_PORTAL_FETCH_TOKEN,
    )
    .unwrap();
    assert!(load_artifact_fetch_role_tokens(&env, &[Some(OPERATOR_TOKEN)]).is_err());
    std::fs::write(
        dir.join("mac-node-artifact-fetch.pg-proxy.token"),
        MAC_PG_PROXY_FETCH_TOKEN,
    )
    .unwrap();

    // Legacy unbound mac-node-artifact-fetch.token fails closed.
    std::fs::write(
        dir.join("mac-node-artifact-fetch.token"),
        "99999999999999999999999999999999",
    )
    .unwrap();
    assert!(load_artifact_fetch_role_tokens(&env, &[Some(OPERATOR_TOKEN)]).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}
