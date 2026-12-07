//! Unit tests for `forge_studio::relay` configuration, protocol admission, and
//! loopback HTTP/1.1 transport framing.

use super::{
    https_authority, is_destination, LoopbackHttpTransport, ProjectGrant, RelayConfigError,
    RelayRejection, RelayTransportRequest, RelayTransportResponse, StudioConfig, StudioRelay,
    StudioRelayFactory, MAX_REQUEST_BYTES,
};
use forge_core::ingress::{Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

struct StubTransport {
    calls: Arc<AtomicUsize>,
    status: u16,
    body: Vec<u8>,
}

impl IoClient for StubTransport {
    type Request = RelayTransportRequest;
    type Response = RelayTransportResponse;
    type Error = RelayRejection;

    fn execute(&self, _request: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(RelayTransportResponse {
            status: self.status,
            body: self.body.clone(),
        })
    }
}

fn header(destination: &str, request_id: &str) -> Header {
    Header::new(RouteKey::new(destination, 1).unwrap(), request_id).unwrap()
}

#[test]
fn destination_allowlist_matches_six_studio_routes() {
    for route in [
        "game.project.list",
        "game.project.get",
        "game.build.submit",
        "game.build.get",
        "game.build.cancel",
        "game.artifact.get",
    ] {
        assert!(is_destination(route));
    }
    assert!(!is_destination("ide.inspect"));
    assert!(!is_destination("game.project.delete"));
}

#[test]
fn config_validation_rejects_bad_origin_endpoint_and_relative_token() {
    let ok = StudioConfig {
        endpoint: "127.0.0.1:9000".parse::<SocketAddr>().unwrap(),
        token_file: PathBuf::from("/tmp/studio.token"),
        preview_origin: "https://preview.example.test".into(),
    };
    assert_eq!(ok.validate(), Ok(()));
    assert_eq!(
        https_authority("https://preview.example.test:8443"),
        Ok("preview.example.test:8443")
    );

    let bad_origin = StudioConfig {
        preview_origin: "http://preview.example.test".into(),
        ..ok.clone()
    };
    assert!(matches!(
        bad_origin.validate(),
        Err(RelayConfigError::InvalidPreviewOrigin(_))
    ));

    let bad_ip = StudioConfig {
        endpoint: "192.0.2.1:9000".parse::<SocketAddr>().unwrap(),
        ..ok.clone()
    };
    assert_eq!(bad_ip.validate(), Err(RelayConfigError::InvalidEndpoint));

    let bad_path = StudioConfig {
        token_file: PathBuf::from("relative/studio.token"),
        ..ok
    };
    assert_eq!(bad_path.validate(), Err(RelayConfigError::InvalidEndpoint));
}

#[test]
fn factory_reports_missing_token_only_at_create() {
    let config = StudioConfig {
        endpoint: "127.0.0.1:9000".parse::<SocketAddr>().unwrap(),
        token_file: PathBuf::from("/nonexistent/forge-studio-relay-absent.token"),
        preview_origin: "https://preview.example.test".into(),
    };
    assert_eq!(config.validate(), Ok(()));
    let factory = StudioRelayFactory::from_config(config);
    assert!(matches!(
        factory.create(),
        Err(RelayConfigError::InvalidTokenFile)
    ));
}

#[test]
fn relay_filters_project_list_and_denies_ungranted_projects_before_transport() {
    let revision = "a".repeat(40);
    let calls = Arc::new(AtomicUsize::new(0));
    let transport = StubTransport {
        calls: Arc::clone(&calls),
        status: 200,
        body: serde_json::to_vec(&json!({
            "kind": "game_projects_listed",
            "request_id": "req-1",
            "projects": [
                {"node": "lab", "project": "allowed", "revision": revision, "profiles": ["static-web"]},
                {"node": "lab", "project": "denied", "revision": revision, "profiles": ["static-web"]}
            ]
        }))
        .unwrap(),
    };
    let relay = StudioRelay::with_transport(transport, "https://preview.example.test");
    let projects = vec!["allowed".to_string()];
    let grants = [ProjectGrant {
        node: "lab",
        projects: &projects,
    }];
    let deadline = Instant::now() + Duration::from_secs(5);

    let denied_body = serde_json::to_vec(&json!({
        "kind": "game_project_get",
        "request_id": "req-1",
        "project": {"node": "lab", "project": "denied"}
    }))
    .unwrap();
    assert_eq!(
        relay.dispatch(
            &header("game.project.get", "req-1"),
            &denied_body,
            &grants,
            deadline,
        ),
        Err(RelayRejection::Denied)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let list_body = serde_json::to_vec(&json!({
        "kind": "game_project_list",
        "request_id": "req-1"
    }))
    .unwrap();
    let (status, clean) = relay
        .dispatch(
            &header("game.project.list", "req-1"),
            &list_body,
            &grants,
            deadline,
        )
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let parsed: Value = serde_json::from_slice(&clean).unwrap();
    let listed = parsed["projects"].as_array().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["project"], "allowed");

    let huge = vec![b' '; MAX_REQUEST_BYTES + 1];
    assert_eq!(
        relay.dispatch(
            &header("game.project.list", "req-1"),
            &huge,
            &grants,
            deadline
        ),
        Err(RelayRejection::Limit)
    );
}

#[test]
fn relay_enforces_preview_origin_on_artifact_reply() {
    let calls = Arc::new(AtomicUsize::new(0));
    let transport = StubTransport {
        calls: Arc::clone(&calls),
        status: 200,
        body: serde_json::to_vec(&json!({
            "kind": "game_artifact_opened",
            "request_id": "req-2",
            "artifact": {
                "sha256": "b".repeat(64),
                "bytes": 128,
                "preview_url": "https://other.example.test/preview/abc"
            }
        }))
        .unwrap(),
    };
    let relay = StudioRelay::with_transport(transport, "https://preview.example.test");
    let projects = vec!["allowed".to_string()];
    let grants = [ProjectGrant {
        node: "lab",
        projects: &projects,
    }];
    let body = serde_json::to_vec(&json!({
        "kind": "game_artifact_get",
        "request_id": "req-2",
        "project": {"node": "lab", "project": "allowed"},
        "build_id": "01234567-89ab-cdef-0123-456789abcdef"
    }))
    .unwrap();
    assert_eq!(
        relay.dispatch(
            &header("game.artifact.get", "req-2"),
            &body,
            &grants,
            Instant::now() + Duration::from_secs(5),
        ),
        Err(RelayRejection::Unavailable)
    );
}

#[test]
fn loopback_http_transport_sends_canonical_headers_and_parses_reply() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let token = "0123456789abcdef".repeat(4);
    let expected_auth = format!("Bearer {token}");

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "POST /v1/dispatch HTTP/1.1\r\n");
        let mut headers = BTreeMap::new();
        loop {
            line.clear();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.trim_end().split_once(": ").unwrap();
            headers.insert(name.to_ascii_lowercase(), value.to_owned());
        }
        assert_eq!(headers["authorization"], expected_auth);
        assert_eq!(headers["forge-destination"], "game.project.list");
        assert_eq!(headers["forge-request-id"], "req-loopback");
        assert_eq!(headers["forge-envelope-version"], "1");
        assert_eq!(headers["forge-contract-version"], "1");
        let len: usize = headers["content-length"].parse().unwrap();
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).unwrap();
        assert_eq!(
            body,
            br#"{"kind":"game_project_list","request_id":"req-loopback"}"#
        );

        let reply = r#"{"kind":"game_projects_listed","request_id":"req-loopback","projects":[]}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
    });

    let transport = LoopbackHttpTransport::new(addr, token);
    let response = transport
        .execute(RelayTransportRequest {
            destination: "game.project.list",
            request_id: "req-loopback".into(),
            body: br#"{"kind":"game_project_list","request_id":"req-loopback"}"#.to_vec(),
            deadline: Instant::now() + Duration::from_secs(5),
        })
        .unwrap();
    assert_eq!(response.status, 200);
    let parsed: Value = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(parsed["kind"], "game_projects_listed");
    server.join().unwrap();
}
