use super::super::emit::{dispatch, StageEmitter, StageRequest};
use crate::verifier::{ActionRequest, Config};
use forge_core::io_client::IoClient;
use serde_json::json;
use std::io::{Read, Write};
use std::time::{Duration, Instant};
use std::{cell::RefCell, rc::Rc};
type SeenEvents = Rc<RefCell<Vec<(String, String, String, String)>>>;
#[derive(Clone)]
struct Fake {
    seen: SeenEvents,
    error: bool,
    delay: Duration,
}
impl IoClient for Fake {
    type Request = StageRequest;
    type Response = ();
    type Error = String;
    fn execute(&self, r: StageRequest) -> Result<(), String> {
        let _bounded_deadline = r.deadline;
        self.seen.borrow_mut().push((
            r.event.event_kind.value().into(),
            r.event.stage_name.unwrap(),
            r.event.delivery_id,
            r.request_id,
        ));
        std::thread::sleep(self.delay);
        if self.error {
            Err("untrusted remote secret must never be logged".into())
        } else {
            Ok(())
        }
    }
}
fn inputs() -> (ActionRequest, Config) {
    let request=serde_json::from_value(json!({"version":4,"action_id":"00000000-0000-0000-0000-000000000001","workflow_id":"00000000-0000-0000-0000-000000000002","project_alias":"homelab","candidate_commit":"a".repeat(40),"candidate_tree":"b".repeat(40),"expected_main":"c".repeat(40),"gate_manifest_sha256":"forge-sdlc-jenkins-v4:branch/feature-codex-abc","bundle_sha256":"d".repeat(64),"verification_profile":"forge-sdlc-jenkins-v4","correlation_id":"00000000-0000-0000-0000-000000000003","branch_scope":"branch/feature-codex-abc"})).unwrap();
    let config=serde_json::from_value(json!({"version":1,"result_version":4,"child_sha256":"b".repeat(64),"verification_profile":"forge-sdlc-jenkins-v4","verifier_sha256":"a".repeat(64),"policy_sha256":"c".repeat(64),"policy_path":"/opt/forge-ci/native-verifier-aaaaaaaaaaaaaaaa/policy.json","projects":["homelab"],"build_user":"forge_ci","submitter_user":"jenkins","spool_root":"/uncreated/spool","results_root":"/uncreated/results","work_root":"/uncreated/work","toolchain":"/uncreated/toolchain","cargo_registry":"/uncreated/registry","node_modules":"/uncreated/nodes","timeout_seconds":60})).unwrap();
    (request, config)
}
#[test]
fn logical_events_bind_frozen_identity_and_group_phase_boundaries() {
    let (request, config) = inputs();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let fake = Fake {
        seen: seen.clone(),
        error: false,
        delay: Duration::ZERO,
    };
    let mut emitter = StageEmitter::from_identity(
        &request,
        &config,
        fake,
        Some("123"),
        Some("forge-native-candidate"),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    for index in 0..45 {
        assert!(emitter.started(index, deadline).is_none());
        assert!(emitter.completed(index, true, deadline).is_none())
    }
    let records = seen.borrow();
    assert_eq!(records.len(), 6);
    assert_eq!(
        records.iter().map(|v| v.1.as_str()).collect::<Vec<_>>(),
        [
            "source-preflight",
            "source-preflight",
            "check",
            "check",
            "in-memory-backend",
            "in-memory-backend"
        ]
    );
    assert_ne!(records[0].2, records[1].2);
}
#[test]
fn invalid_identity_is_effect_free_and_failure_stops_future_logical_events() {
    let (request, config) = inputs();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let fake = Fake {
        seen: seen.clone(),
        error: false,
        delay: Duration::ZERO,
    };
    assert!(StageEmitter::from_identity(
        &request,
        &config,
        fake.clone(),
        Some("001"),
        Some("forge-native-candidate")
    )
    .is_err());
    assert!(StageEmitter::from_identity(
        &request,
        &config,
        fake.clone(),
        Some("1"),
        Some("forged-job")
    )
    .is_err());
    assert!(seen.borrow().is_empty());
    let mut emitter = StageEmitter::from_identity(
        &request,
        &config,
        fake,
        Some("1"),
        Some("forge-native-candidate"),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    emitter.started(0, deadline);
    emitter.completed(0, false, deadline);
    emitter.started(1, deadline);
    emitter.completed(1, true, deadline);
    assert_eq!(seen.borrow().len(), 2);
}
#[test]
fn retries_are_bounded_replay_identical_and_budget_failure_sanitized() {
    let (request, config) = inputs();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let fake = Fake {
        seen: seen.clone(),
        error: true,
        delay: Duration::from_millis(5),
    };
    let mut emitter = StageEmitter::from_identity(
        &request,
        &config,
        fake,
        Some("1"),
        Some("forge-native-candidate"),
    )
    .unwrap();
    emitter.budget = Duration::from_millis(6);
    let deadline = Instant::now() + Duration::from_secs(1);
    let code = emitter.started(0, deadline).unwrap();
    assert!(["runner_unavailable", "budget_exhausted"].contains(&code.as_str()));
    assert!(seen.borrow().len() <= 2);
    if seen.borrow().len() == 2 {
        assert_eq!(seen.borrow()[0], seen.borrow()[1]);
    }
    let before = seen.borrow().len();
    emitter.completed(0, true, deadline);
    assert_eq!(seen.borrow().len(), before);
}
#[test]
fn actual_loopback_transport_checks_ack_identity_and_total_deadline() {
    struct Capture(Rc<RefCell<Option<StageRequest>>>);
    impl IoClient for Capture {
        type Request = StageRequest;
        type Response = ();
        type Error = String;
        fn execute(&self, request: StageRequest) -> Result<(), String> {
            self.0.replace(Some(request));
            Ok(())
        }
    }
    for mode in ["valid", "wrong", "slow"] {
        let (request, config) = inputs();
        let captured = Rc::new(RefCell::new(None));
        let mut emitter = StageEmitter::from_identity(
            &request,
            &config,
            Capture(captured.clone()),
            Some("123"),
            Some("forge-native-candidate"),
        )
        .unwrap();
        emitter.started(0, Instant::now() + Duration::from_secs(2));
        let mut packet = captured.borrow_mut().take().unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let n = stream.read(&mut buffer).unwrap();
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buffer[..n]);
                if let Some(at) = raw.windows(4).position(|v| v == b"\r\n\r\n") {
                    let header = std::str::from_utf8(&raw[..at]).unwrap();
                    let count = header
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .unwrap()
                        .parse::<usize>()
                        .unwrap();
                    if raw.len() >= at + 4 + count {
                        break;
                    }
                }
                assert!(raw.len() < 8192);
            }
            let at = raw.windows(4).position(|v| v == b"\r\n\r\n").unwrap();
            let header = std::str::from_utf8(&raw[..at]).unwrap();
            assert!(header.contains("Authorization: Bearer "));
            let event: serde_json::Value = serde_json::from_slice(&raw[at + 4..]).unwrap();
            assert_eq!(event["action_id"], "00000000-0000-0000-0000-000000000001");
            assert_eq!(event["build_number"], 123);
            let request_id = if mode == "wrong" {
                "wrong-request".to_string()
            } else {
                event["request_id"].as_str().unwrap().to_string()
            };
            let response=serde_json::to_vec(&json!({"protocol_version":1,"event":{"kind":"jenkins_event_emitted","request_id":request_id}})).unwrap();
            if mode == "slow" {
                std::thread::sleep(Duration::from_millis(120));
            }
            let header = format!(
                "HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                response.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&response);
        });
        packet.deadline = Instant::now()
            + if mode == "slow" {
                Duration::from_millis(30)
            } else {
                Duration::from_secs(2)
            };
        let before = Instant::now();
        let result = dispatch(packet, &"a".repeat(64), address);
        if mode == "valid" {
            assert!(result.is_ok())
        } else {
            assert!(result.is_err())
        }
        if mode == "slow" {
            assert!(before.elapsed() < Duration::from_secs(1));
        }
        server.join().unwrap();
    }
}
