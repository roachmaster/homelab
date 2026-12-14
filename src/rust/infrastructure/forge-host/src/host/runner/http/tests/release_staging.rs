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

#[test]
fn q17_slice4_release_staging_covers_constructors_reader_errors_and_http_guards() {
    use forge_work::kernel::KernelError;

    let root = std::env::temp_dir().join(format!("forge-staging-s4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("releases/v1/subdir")).unwrap();
    std::fs::write(root.join("releases/v1/ok.bin"), b"hello").unwrap();

    // 1. GlobalReleaseDirReader::new, NotFound, non-file directory, offset > total_bytes
    let reader = GlobalReleaseDirReader::new(root.clone());
    assert_eq!(reader.hash_passes(), 0);
    let nf = reader.execute(ReleaseFileLookup {
        version: "v1".into(),
        relative_path: "missing.bin".into(),
        offset: 0,
        max_bytes: 16,
        expected_sha256: None,
    });
    assert!(matches!(nf, Err(ArtifactFetchError::NotFound(_))));
    let dir_err = reader.execute(ReleaseFileLookup {
        version: "v1".into(),
        relative_path: "subdir".into(),
        offset: 0,
        max_bytes: 16,
        expected_sha256: None,
    });
    assert!(matches!(dir_err, Err(ArtifactFetchError::Invalid(_))));
    let off_err = reader.execute(ReleaseFileLookup {
        version: "v1".into(),
        relative_path: "ok.bin".into(),
        offset: 99,
        max_bytes: 16,
        expected_sha256: None,
    });
    assert!(matches!(off_err, Err(ArtifactFetchError::Invalid(_))));

    // 2. ServiceStagerIngress::for_postgres & ReleaseArtifactFetchIngress::for_global_roots + validation errors
    let mut pg = forge_postgres::PgConfig::new("mission-control");
    pg.host = "/nonexistent/staging-s4".into();
    let _pg_stager = ServiceStagerIngress::for_postgres(pg.clone(), STAGER_TOKEN.into());

    assert!(ReleaseArtifactFetchIngress::for_global_roots(
        root.clone(),
        None,
        BTreeMap::new(),
    )
    .is_err());
    assert!(ReleaseArtifactFetchIngress::for_global_roots(
        root.clone(),
        None,
        BTreeMap::from([("-bad-role".into(), MAC_PORTAL_FETCH_TOKEN.into())]),
    )
    .is_err());
    assert!(ReleaseArtifactFetchIngress::for_global_roots(
        root.clone(),
        None,
        BTreeMap::from([("portal".into(), "not-hex-short".into())]),
    )
    .is_err());
    assert!(ReleaseArtifactFetchIngress::for_global_roots(
        root.clone(),
        None,
        BTreeMap::from([
            ("portal".into(), MAC_PORTAL_FETCH_TOKEN.into()),
            ("pg-proxy".into(), MAC_PORTAL_FETCH_TOKEN.into()),
        ]),
    )
    .is_err());
    let _valid_fetch = ReleaseArtifactFetchIngress::for_global_roots(
        root.clone(),
        None,
        BTreeMap::from([("portal".into(), MAC_PORTAL_FETCH_TOKEN.into())]),
    )
    .unwrap();

    // 3. load_artifact_fetch_role_tokens: nonexistent dir -> empty, invalid role filename -> error
    let missing_env = HashMap::from([(
        "CREDENTIALS_DIRECTORY".to_string(),
        root.join("no-such-dir").to_string_lossy().into_owned(),
    )]);
    assert!(load_artifact_fetch_role_tokens(&missing_env, &[])
        .unwrap()
        .is_empty());
    let bad_cred_dir = root.join("bad-creds");
    std::fs::create_dir_all(&bad_cred_dir).unwrap();
    std::fs::write(
        bad_cred_dir.join("mac-node-artifact-fetch.BAD_ROLE.token"),
        MAC_PORTAL_FETCH_TOKEN,
    )
    .unwrap();
    let bad_env = HashMap::from([(
        "CREDENTIALS_DIRECTORY".to_string(),
        bad_cred_dir.to_string_lossy().into_owned(),
    )]);
    assert!(load_artifact_fetch_role_tokens(&bad_env, &[]).is_err());

    // 4. Error-returning reader & kernel store through HTTP dispatch_restart_request / dispatch_artifact_fetch
    struct ScriptedErrReader(Mutex<std::collections::VecDeque<Result<ReleaseFileSlice, ArtifactFetchError>>>);
    impl IoClient for ScriptedErrReader {
        type Request = ReleaseFileLookup;
        type Response = ReleaseFileSlice;
        type Error = ArtifactFetchError;
        fn execute(&self, _req: ReleaseFileLookup) -> Result<ReleaseFileSlice, ArtifactFetchError> {
            self.0.lock().unwrap().pop_front().unwrap()
        }
    }
    struct ScriptedErrStore(Mutex<std::collections::VecDeque<KernelError>>);
    impl IoClient for ScriptedErrStore {
        type Request = forge_work::kernel::KernelStoreRequest;
        type Response = forge_work::kernel::KernelStoreResponse;
        type Error = KernelError;
        fn execute(
            &self,
            _req: forge_work::kernel::KernelStoreRequest,
        ) -> Result<forge_work::kernel::KernelStoreResponse, KernelError> {
            Err(self.0.lock().unwrap().pop_front().unwrap())
        }
    }

    let err_reader = Arc::new(ScriptedErrReader(Mutex::new(
        std::collections::VecDeque::from([
            Err(ArtifactFetchError::Forbidden("denied".into())),
            Err(ArtifactFetchError::Invalid("bad")),
            Err(ArtifactFetchError::NotFound("missing".into())),
            Err(ArtifactFetchError::Integrity("mismatch".into())),
            Err(ArtifactFetchError::Io("disk".into())),
        ]),
    )));
    let err_store = Arc::new(ScriptedErrStore(Mutex::new(
        std::collections::VecDeque::from([
            KernelError::Validation("bad".into()),
            KernelError::Conflict("dup".into()),
            KernelError::Store("down".into()),
        ]),
    )));

    let services = Arc::new(Services {
        release_publisher: None,
        service_stager: Some(ServiceStagerIngress::with_store(
            err_store,
            "mission-control".into(),
            STAGER_TOKEN.into(),
        )),
        artifact_fetch: Some(
            ReleaseArtifactFetchIngress::with_reader_roles(
                err_reader,
                BTreeMap::from([("portal".into(), MAC_PORTAL_FETCH_TOKEN.into())]),
            )
            .unwrap(),
        ),
        github_observer: None,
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

    // Restart request guard branches: wrong path 404, wrong method 405, wrong dest 400, missing req_id 400, bad JSON 400
    let (s, _, _) = dispatch_req(port, "POST", "/wrong", STAGER_TOKEN, RESTART_REQUEST_DESTINATION, "r1", &json!({}));
    assert_eq!(s, 404);
    let (s, _, _) = dispatch_req(port, "GET", CANONICAL_DISPATCH, STAGER_TOKEN, RESTART_REQUEST_DESTINATION, "r2", &json!({}));
    assert_eq!(s, 405);
    let (s, _, _) = dispatch_req(port, "POST", CANONICAL_DISPATCH, STAGER_TOKEN, "wrong.dest", "r3", &json!({}));
    assert_eq!(s, 401);
    let (s, _, _) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {STAGER_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {RESTART_REQUEST_DESTINATION}\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400);
    let (s, _, _) = dispatch_req(port, "POST", CANONICAL_DISPATCH, STAGER_TOKEN, RESTART_REQUEST_DESTINATION, "r4", &json!({"bad":1}));
    assert_eq!(s, 400);

    // Restart store error mappings: Validation -> 400, Conflict -> 409, Store -> 503
    let valid_restart = json!({
        "service_role": "portal",
        "namespace": "mission-control",
        "deployment": "forge-portal",
        "from_version": "000147-11111111",
        "target_version": "000148-ee58a139",
        "promotion_seq": 148,
        "abi_epoch": 12,
        "staged_manifest_sha256": "a".repeat(64),
        "coupled_roles": []
    });
    let valid_req_id = restart_request_id("portal", "000148-ee58a139");
    for (idx, expected) in [(1, 400), (2, 409), (3, 503)] {
        let (s, _, b) = dispatch_req(
            port,
            "POST",
            CANONICAL_DISPATCH,
            STAGER_TOKEN,
            RESTART_REQUEST_DESTINATION,
            &valid_req_id,
            &valid_restart,
        );
        assert_eq!(s, expected, "restart error mapping {idx}: {b}");
    }

    // Artifact fetch guard branches: wrong path 404, wrong method 405, wrong dest 400, missing req_id 400, bad JSON 400
    let (s, _, _) = dispatch_req(port, "POST", "/wrong", MAC_PORTAL_FETCH_TOKEN, ARTIFACT_FETCH_DESTINATION, "f1", &json!({}));
    assert_eq!(s, 404);
    let (s, _, _) = dispatch_req(port, "GET", CANONICAL_DISPATCH, MAC_PORTAL_FETCH_TOKEN, ARTIFACT_FETCH_DESTINATION, "f2", &json!({}));
    assert_eq!(s, 405);
    let (s, _, _) = dispatch_req(port, "POST", CANONICAL_DISPATCH, MAC_PORTAL_FETCH_TOKEN, "wrong.dest", "f3", &json!({}));
    assert_eq!(s, 401);
    let (s, _, _) = send_raw(
        port,
        &format!(
            "POST {CANONICAL_DISPATCH} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {MAC_PORTAL_FETCH_TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: {ARTIFACT_FETCH_DESTINATION}\r\nConnection: close\r\n\r\n{{}}"
        ),
    );
    assert_eq!(s, 400);
    let (s, _, _) = dispatch_req(port, "POST", CANONICAL_DISPATCH, MAC_PORTAL_FETCH_TOKEN, ARTIFACT_FETCH_DESTINATION, "f4", &json!({"bad":1}));
    assert_eq!(s, 400);

    // Artifact fetch reader error mappings: Forbidden->403, Invalid->400, NotFound->404, Integrity->409, Io->503
    let valid_fetch = json!({
        "version": "000148-ee58a139",
        "role": "portal",
        "artifact_path": "bin/forge-portal",
        "manifest_sha256": "a".repeat(64),
        "offset": 0,
        "max_bytes": 1024
    });
    for (idx, expected) in [(1, 403), (2, 400), (3, 404), (4, 409), (5, 503)] {
        let (s, _, b) = dispatch_req(
            port,
            "POST",
            CANONICAL_DISPATCH,
            MAC_PORTAL_FETCH_TOKEN,
            ARTIFACT_FETCH_DESTINATION,
            &format!("f-err-{idx}"),
            &valid_fetch,
        );
        assert_eq!(s, expected, "fetch error mapping {idx}: {b}");
    }

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
    let _ = std::fs::remove_dir_all(&root);
}
