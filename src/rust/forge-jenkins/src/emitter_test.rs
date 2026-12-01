use super::*;
use crate::events::JenkinsEventEmitParams;
use std::sync::{Arc, Mutex};

fn event() -> JenkinsEventEmit {
    JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: "homelab".to_string(),
        jenkins_instance: "primary".to_string(),
        job_name: "forge-native-candidate".to_string(),
        delivery_id: "d-1".to_string(),
        event_kind: "build_queued".to_string(),
        occurred_at: "2026-11-27T00:00:00Z".to_string(),
        summary: "queued".to_string(),
        queue_id: Some(7),
        ..Default::default()
    })
    .expect("event")
}

type DispatchRequests = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

struct StubConnection {
    response: (i64, Vec<u8>),
    seen: DispatchRequests,
}

impl DispatchConnection for StubConnection {
    fn post(
        &mut self,
        path: &str,
        body: &[u8],
        _headers: &[(String, String)],
    ) -> Result<(i64, Vec<u8>), JenkinsEmitterError> {
        self.seen
            .lock()
            .expect("lock")
            .push((path.to_string(), body.to_vec()));
        Ok(self.response.clone())
    }
}

#[test]
fn http_emitter_validates_the_accepted_envelope() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    let factory: ConnectionFactory = Box::new(move |_, _, _| {
        Ok(Box::new(StubConnection {
            response: (
                202,
                serde_json::json!({
                    "protocol_version": 1,
                    "event": {
                        "kind": "jenkins_event_emitted",
                        "request_id": "req-1",
                        "event_id": "e-1",
                        "sequence": 3
                    }
                })
                .to_string()
                .into_bytes(),
            ),
            seen: seen_clone.clone(),
        }) as Box<dyn DispatchConnection>)
    });
    let emitter =
        HttpDispatchJenkinsEmitter::with_factory("token", "127.0.0.1", 18083, 5.0, factory)
            .expect("emitter");
    let receipt = emitter.emit(&event(), Some("req-1")).expect("receipt");
    assert_eq!(receipt["event_id"], "e-1");
    assert!(receipt.get("kind").is_none());
    let error = emitter.emit(&event(), Some("other")).unwrap_err();
    assert_eq!(error.code, "invalid_runner_response");
    assert_eq!(seen.lock().expect("lock").len(), 2);
}

#[test]
fn http_emitter_rejects_non_loopback_and_bad_ids() {
    assert!(HttpDispatchJenkinsEmitter::new("token", "example.com", 18083, 5.0).is_err());
    assert!(HttpDispatchJenkinsEmitter::new("token", "127.0.0.1", 18083, 0.1).is_err());
    let emitter =
        HttpDispatchJenkinsEmitter::new("token", "127.0.0.1", 18083, 5.0).expect("emitter");
    let error = emitter.emit(&event(), Some("bad id!")).unwrap_err();
    assert_eq!(error.code, "invalid_request_id");
}

#[test]
fn request_id_rules() {
    assert!(request_id_valid("jk-abc:1.2_3"));
    assert!(!request_id_valid(""));
    assert!(!request_id_valid("has space"));
    assert!(!request_id_valid(&"x".repeat(129)));
}
