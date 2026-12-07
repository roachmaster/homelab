//! Scoped replay keys, uncertain receipts and zero-I/O authorization failures.
use super::*;
use crate::db::{SubmitResponse, SubmitTransportError};
use forge_core::io_client::IoClient;
use std::sync::Mutex;

#[derive(Default)]
struct Dispatch {
    observed: Mutex<Vec<Value>>,
}
impl IoClient for Dispatch {
    type Request = SubmitRequest;
    type Response = SubmitResponse;
    type Error = SubmitTransportError;
    fn execute(&self, req: SubmitRequest) -> Result<SubmitResponse, SubmitTransportError> {
        assert_eq!(req.destination, "ide.work.cancel");
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let mut log = self.observed.lock().unwrap();
        log.push(body.clone());
        if log.len() == 1 {
            return Err(SubmitTransportError::Unavailable);
        }
        let mut event = json!({"kind":"work_cancel_recorded","request_id":req.request_id,"project_alias":"lab","task_id":body["task_id"],
            "base_revision":3,"revision":4,"status":"cancelled"});
        match log.len() {
            4 => event["request_id"] = json!("stale"),
            5 => event["base_revision"] = json!(2),
            6 => {
                return Ok(SubmitResponse {
                    status: 409,
                    body: vec![],
                })
            }
            _ => {}
        }
        Ok(SubmitResponse {
            status: 200,
            body: serde_json::to_vec(&json!({"protocol_version":1,"event":event})).unwrap(),
        })
    }
}

fn principal(id: &str) -> Principal {
    Principal {
        token_id: "token".into(),
        name: "caller".into(),
        subject: Some(id.into()),
        scopes: ["read".into()].into(),
    }
}

#[test]
fn lost_receipts_preserve_the_same_subject_key_and_validate_the_reply() {
    let caller = principal("static:000000000001");
    let other = principal("oauth:client-two");
    let config=Config::load(&json!({"credential_file":"/private/token","dispatch_url":"http://127.0.0.1/forge/v1/dispatch",
        "grants":[{"subject":caller.subject,"project_alias":"lab","operation":"cancel"},{"subject":other.subject,"project_alias":"lab","operation":"cancel"}]})).unwrap();
    let dispatch = Arc::new(Dispatch::default());
    let controls = Controls {
        config,
        client: dispatch.clone(),
    };
    let args = json!({"project_alias":"lab","expected_revision":3,"idempotency_key":"one-key","task_id":Uuid::from_u128(1)});
    assert_eq!(controls.tools(&caller).len(), 1);
    let denied = principal("oauth:foreign");
    assert!(controls.tools(&denied).is_empty());
    assert_eq!(
        controls
            .execute("forge.work_cancel", &denied, &args)
            .unwrap_err(),
        DENIED
    );
    assert_eq!(
        controls
            .execute("forge.decide", &caller, &args)
            .unwrap_err(),
        DENIED
    );
    assert!(dispatch.observed.lock().unwrap().is_empty());
    let cancel = |p| controls.execute("forge.work_cancel", p, &args);
    assert_eq!(cancel(&caller).unwrap_err(), UNCERTAIN);
    assert_eq!(cancel(&caller).unwrap()["revision"], 4);
    assert_eq!(cancel(&other).unwrap()["status"], "cancelled");
    assert_eq!(cancel(&caller).unwrap_err(), UNCERTAIN);
    assert_eq!(cancel(&caller).unwrap_err(), UNCERTAIN);
    assert!(cancel(&caller).unwrap_err().contains("conflicts"));
    let log = dispatch.observed.lock().unwrap();
    assert_eq!(log[0]["idempotency_key"], log[1]["idempotency_key"]);
    assert_ne!(log[0]["idempotency_key"], log[2]["idempotency_key"]);
    assert_ne!(log[0]["request_id"], log[1]["request_id"]);
}

#[test]
fn revise_forwards_feedback_and_canonical_id_before_receipt_validation() {
    struct Decision(Mutex<Vec<Value>>);
    impl IoClient for Decision {
        type Request = SubmitRequest;
        type Response = SubmitResponse;
        type Error = SubmitTransportError;
        fn execute(&self, req: SubmitRequest) -> Result<SubmitResponse, SubmitTransportError> {
            assert_eq!(req.destination, "ide.work.plan.decide");
            let body: Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(body["note"], "Explain the rollback.");
            assert_eq!(body["decision"], "revise");
            assert_eq!(body["task_id"], "abcdef00-0000-4000-8000-000000000001");
            assert_eq!(
                body["plan_attempt_id"],
                "abcdef00-0000-4000-8000-000000000002"
            );
            self.0.lock().unwrap().push(body.clone());
            Ok(SubmitResponse{status:202,body:serde_json::to_vec(&json!({"protocol_version":1,"event":{
                "kind":"work_plan_decided","request_id":req.request_id,"project_alias":"lab","task_id":body["task_id"],"status":"queued","base_revision":3,"revision":4
            }})).unwrap()})
        }
    }
    let caller = principal("static:000000000001");
    let client = Arc::new(Decision(Mutex::new(vec![])));
    let controls=Controls{config:Config::load(&json!({"credential_file":"/private/token","dispatch_url":"http://127.0.0.1/forge/v1/dispatch",
        "grants":[{"subject":caller.subject,"project_alias":"lab","operation":"decide","agent_profile":"planner"}]})).unwrap(),client:client.clone()};
    let mut args = json!({"project_alias":"lab","task_id":"ABCDEF00000040008000000000000001","plan_attempt_id":"ABCDEF00-0000-4000-8000-000000000002",
        "plan_sha256":"a".repeat(64),"approve":false,"agent_profile":"planner","expected_revision":3,"idempotency_key":"revise-1"});
    for bad in [
        "".to_owned(),
        "  ".into(),
        "nul\0byte".into(),
        "x".repeat(2049),
    ] {
        args["note"] = json!(bad);
        assert!(controls.execute("forge.decide", &caller, &args).is_err());
    }
    assert!(client.0.lock().unwrap().is_empty());
    args["note"] = json!("Explain the rollback.");
    let receipt = controls.execute("forge.decide", &caller, &args).unwrap();
    assert_eq!(receipt["revision"], 4);
    assert_eq!(client.0.lock().unwrap().len(), 1);
}
