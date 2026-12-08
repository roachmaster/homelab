//! Submit intent replay, admission, and durable receipt projection through the work API.

use super::fixtures::{service, submit_body, summary, StubCatalog, StubPorts};
use crate::work_api::{decode, NoPolicyIdentity, WorkApiService, WorkDestination};
use crate::work_config::rejected_reason;
use crate::work_requests::{AcceptRequest, CancelRequest, ResumeRequest, SubmitRequest};
use crate::{
    Actor, ActorKind, ControlOutcome, PolicyIdentity, WorkAdmissionPort, WorkCatalog, WorkError,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
enum Call {
    Replay(SubmitRequest),
    Submit(SubmitRequest),
}

#[derive(Default)]
struct AdmissionFixture {
    replay: Option<Result<ControlOutcome, WorkError>>,
    calls: Mutex<Vec<Call>>,
}

impl WorkAdmissionPort for AdmissionFixture {
    fn submit_replay(&self, request: &SubmitRequest) -> Result<Option<ControlOutcome>, WorkError> {
        self.calls
            .lock()
            .unwrap()
            .push(Call::Replay(request.clone()));
        self.replay.clone().transpose()
    }

    fn submit(&self, request: &SubmitRequest) -> Result<ControlOutcome, WorkError> {
        assert!(
            self.replay.is_none(),
            "a stored intent cannot admit a second submission"
        );
        self.calls
            .lock()
            .unwrap()
            .push(Call::Submit(request.clone()));
        let mut task = summary();
        task.recipe_digest.clone_from(&request.recipe_digest);
        Ok(ControlOutcome {
            receipt_id: Uuid::from_u128(9),
            task,
            replayed: false,
            recorded_receipt: None,
        })
    }

    fn cancel(&self, _: &CancelRequest) -> Result<ControlOutcome, WorkError> {
        panic!("submit test attempted cancellation");
    }

    fn accept(&self, _: &AcceptRequest) -> Result<ControlOutcome, WorkError> {
        panic!("submit test attempted acceptance");
    }

    fn resume(&self, _: &ResumeRequest) -> Result<ControlOutcome, WorkError> {
        panic!("submit test attempted resume");
    }

    fn policy_identity(&self, _: &str, _: &str, _: &Value) -> Result<PolicyIdentity, WorkError> {
        panic!("submit test requested a stored policy identity");
    }

    fn policy_drifted(&self, _: Uuid, _: &Value) -> Result<bool, WorkError> {
        panic!("submit test requested a policy drift check");
    }
}

fn submit_service(admission: Arc<AdmissionFixture>, enabled: bool) -> WorkApiService {
    let mut config = service().config;
    config.profiles[0].execution_enabled = enabled;
    let ports = Arc::new(StubPorts);
    WorkApiService::new(
        config,
        ports.clone(),
        admission,
        ports,
        Arc::new(StubCatalog),
        WorkCatalog::new(vec![]),
        None,
        None,
        Arc::new(NoPolicyIdentity),
    )
    .unwrap()
}

fn dispatch_submit(service: &WorkApiService, body: &Value) -> Result<(u16, Value), WorkError> {
    let destination = WorkDestination::Submit;
    let command = decode(destination, "req-1", body).unwrap();
    service.dispatch(destination, "req-1", command, None)
}

#[test]
fn prior_submit_replays_its_durable_receipt_after_the_profile_is_disabled() {
    let mut task = summary();
    task.status = "completed".into();
    task.revision = 7;
    let historical_digest = "c".repeat(64);
    let recorded = json!({
        "task_id": task.task_id.to_string(), "project_alias": "homelab", "revision": 1,
        "status": "queued", "recipe_digest": historical_digest,
        "actor": {"kind": "operator", "id": "private-history"},
    });
    let fixture = Arc::new(AdmissionFixture {
        replay: Some(Ok(ControlOutcome {
            receipt_id: Uuid::from_u128(9),
            task,
            replayed: true,
            recorded_receipt: Some(recorded),
        })),
        ..AdmissionFixture::default()
    });
    let service = submit_service(fixture.clone(), false);

    let (status, response) = dispatch_submit(&service, &submit_body()).unwrap();

    assert_eq!(status, 202);
    assert_eq!(response["event"]["kind"], "work_submitted");
    assert_eq!(response["event"]["revision"], 1);
    assert_eq!(response["event"]["status"], "queued");
    assert_eq!(response["event"]["recipe_digest"], historical_digest);
    assert!(response["event"].get("actor").is_none());
    let calls = fixture.calls.lock().unwrap();
    let [Call::Replay(intent)] = calls.as_slice() else {
        panic!("expected only a durable lookup, got {calls:?}");
    };
    assert_eq!(intent.idempotency_key, "key-1");
    assert!(intent.recipe_digest.is_empty());
}

#[test]
fn first_submit_passes_the_same_intent_with_a_pinned_recipe_to_storage() {
    let fixture = Arc::new(AdmissionFixture::default());
    let service = submit_service(fixture.clone(), true);
    let recipe = service
        .config
        .resolve_recipe("codex-author", "plan")
        .unwrap();

    let (status, response) = dispatch_submit(&service, &submit_body()).unwrap();

    assert_eq!(status, 202);
    assert_eq!(response["event"]["recipe_digest"], recipe.digest);
    let calls = fixture.calls.lock().unwrap();
    let [Call::Replay(intent), Call::Submit(write)] = calls.as_slice() else {
        panic!("expected a lookup followed by one write, got {calls:?}");
    };
    assert_eq!(intent.actor, Actor::new(ActorKind::Operator, "forge-owner"));
    assert_eq!(intent.idempotency_key, "key-1");
    assert_eq!(intent.prompt, "do it");
    assert!(intent.recipe_digest.is_empty());
    assert_eq!(write.recipe_digest, recipe.digest);
    let mut without_recipe = write.clone();
    without_recipe.recipe_digest.clear();
    assert_eq!(&without_recipe, intent);
}

#[test]
fn replay_conflict_and_missing_replay_on_disabled_profile_never_submit() {
    let conflict = WorkError::rejected(409, "idempotency_conflict");
    for (replay, expected) in [
        (Some(Err(conflict.clone())), conflict),
        (None, rejected_reason(403, "denied", "profile_disabled")),
    ] {
        let fixture = Arc::new(AdmissionFixture {
            replay,
            ..AdmissionFixture::default()
        });
        let service = submit_service(fixture.clone(), false);

        assert_eq!(
            dispatch_submit(&service, &submit_body()).unwrap_err(),
            expected
        );
        assert!(matches!(
            fixture.calls.lock().unwrap().as_slice(),
            [Call::Replay(_)]
        ));
    }
}
