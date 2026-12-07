use super::*;
use crate::config::parse_jenkins_config;
use crate::events::{JenkinsEventEmit, JenkinsEventEmitParams};
use crate::store::JenkinsListener;
use serde_json::{json, Value};
use std::collections::VecDeque;

fn config() -> JenkinsConfig {
    parse_jenkins_config(&json!({
        "owner": "leonardo",
        "allowed_projects": ["homelab"],
        "allowed_instances": {"primary": {"origin": "https://jenkins.example.com"}},
        "allowed_jobs": {"homelab": ["forge-native-candidate"]},
        "consumers": [{"name": "observer", "handler": "observation"}]
    }))
    .expect("config")
}

fn record() -> JenkinsEventRecord {
    let emit = JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: "homelab".to_string(),
        jenkins_instance: "primary".to_string(),
        job_name: "forge-native-candidate".to_string(),
        delivery_id: "d-1".to_string(),
        event_kind: "build_completed".to_string(),
        occurred_at: "2026-11-27T00:00:00Z".to_string(),
        summary: "done".to_string(),
        build_number: Some(42),
        build_result: Some("success".to_string()),
        ..Default::default()
    })
    .expect("emit");
    JenkinsEventRecord {
        event_id: "123e4567-e89b-42d3-a456-426614174000".to_string(),
        owner_id: "leonardo".to_string(),
        project_alias: emit.project_alias.clone(),
        sequence: 3,
        jenkins_instance: emit.jenkins_instance.clone(),
        job_name: emit.job_name.clone(),
        delivery_id: emit.delivery_id.clone(),
        event_kind: emit.event_kind,
        occurred_at: emit.occurred_at.clone(),
        received_at: emit.occurred_at.clone(),
        summary: emit.summary.clone(),
        payload_sha256: emit.payload_sha256(),
        build_number: emit.build_number,
        queue_id: emit.queue_id,
        commit_sha: emit.commit_sha.clone(),
        branch: emit.branch.clone(),
        build_result: emit.build_result,
        stage_name: emit.stage_name.clone(),
        stage_status: emit.stage_status,
        duration_ms: emit.duration_ms,
        build_url: emit.build_url.clone(),
        correlation_id: emit.correlation_id.clone(),
        actor: emit.actor.clone(),
        backfilled: false,
        reconciled: false,
        completion_time_estimated: false,
        started_at: emit.started_at.clone(),
        action_id: emit.action_id.clone(),
        branch_scope: emit.branch_scope.clone(),
    }
}

fn delivery() -> JenkinsDeliveryRecord {
    JenkinsDeliveryRecord {
        delivery_row_id: "123e4567-e89b-42d3-a456-426614174001".to_string(),
        event_id: "123e4567-e89b-42d3-a456-426614174000".to_string(),
        owner_id: "leonardo".to_string(),
        project_alias: "homelab".to_string(),
        event_sequence: 3,
        consumer_name: "observer".to_string(),
        status: "leased".to_string(),
        attempt_count: 1,
        max_attempts: 5,
        next_attempt_at: "2026-11-27T00:00:00Z".to_string(),
        created_at: "2026-11-27T00:00:00Z".to_string(),
        updated_at: "2026-11-27T00:00:00Z".to_string(),
        worker_id: Some("jenkins-consumer".to_string()),
        lease_token: Some("123e4567-e89b-42d3-a456-426614174002".to_string()),
        lease_expires_at: None,
        last_error: None,
        receipt_digest: None,
        consumed_at: None,
    }
}

struct FakeListener;
impl JenkinsListener for FakeListener {
    fn wait_for_signal(&mut self, _timeout: f64, _stop: Option<&AtomicBool>) -> bool {
        false
    }
}

#[derive(Debug, PartialEq)]
struct FailedDelivery {
    row: String,
    lease: String,
    reason: String,
    retryable: bool,
    backoff: Option<i64>,
    max_backoff: Option<i64>,
}

#[derive(Default)]
struct FakeStore {
    claims: VecDeque<Option<(JenkinsEventRecord, JenkinsDeliveryRecord)>>,
    completed: Vec<(String, String, String)>,
    failed: Vec<FailedDelivery>,
    upserts: usize,
}

impl JenkinsStorePort for FakeStore {
    fn owner(&self) -> &str {
        "leonardo"
    }
    fn emit(&mut self, _event: &JenkinsEventEmit) -> Result<Value, JenkinsStoreError> {
        unreachable!()
    }
    fn list_events(
        &mut self,
        _p: &str,
        _a: i64,
        _l: i64,
        _j: Option<&str>,
        _k: Option<crate::events::JenkinsEventKind>,
        _c: Option<&str>,
    ) -> Result<Value, JenkinsStoreError> {
        unreachable!()
    }
    fn get_event(&mut self, _p: &str, _e: &str) -> Result<Value, JenkinsStoreError> {
        unreachable!()
    }
    fn list_deliveries(
        &mut self,
        _p: &str,
        _c: Option<&str>,
        _s: Option<&str>,
        _a: i64,
        _ac: Option<&str>,
        _l: i64,
    ) -> Result<Value, JenkinsStoreError> {
        unreachable!()
    }
    fn claim_next(
        &mut self,
        _names: &[String],
        _worker: &str,
        _lease: Option<i64>,
    ) -> Result<Option<(JenkinsEventRecord, JenkinsDeliveryRecord)>, JenkinsStoreError> {
        Ok(self.claims.pop_front().unwrap_or(None))
    }
    fn renew_lease(
        &mut self,
        _row: &str,
        _token: &str,
        _lease: Option<i64>,
    ) -> Result<bool, JenkinsStoreError> {
        Ok(true)
    }
    fn complete_delivery(
        &mut self,
        row: &str,
        token: &str,
        digest: &str,
    ) -> Result<bool, JenkinsStoreError> {
        self.completed
            .push((row.into(), token.into(), digest.into()));
        Ok(true)
    }
    fn fail_delivery(
        &mut self,
        row: &str,
        token: &str,
        error: &str,
        retryable: bool,
        backoff: Option<i64>,
        max_backoff: Option<i64>,
    ) -> Result<Option<String>, JenkinsStoreError> {
        self.failed.push(FailedDelivery {
            row: row.into(),
            lease: token.into(),
            reason: error.into(),
            retryable,
            backoff,
            max_backoff,
        });
        Ok(Some("failed".to_string()))
    }
    fn upsert_observation(
        &mut self,
        _event: &JenkinsEventRecord,
    ) -> Result<Value, JenkinsStoreError> {
        self.upserts += 1;
        Ok(json!({"applied": true}))
    }
    fn get_observation(
        &mut self,
        _p: &str,
        _i: &str,
        _j: &str,
        _k: &str,
    ) -> Result<Option<Value>, JenkinsStoreError> {
        Ok(None)
    }
    fn listen(&mut self) -> Result<Box<dyn JenkinsListener>, JenkinsStoreError> {
        Ok(Box::new(FakeListener))
    }
}

fn consumer_with_claims(
    claims: Vec<JenkinsDeliveryRecord>,
    handlers: Option<BTreeMap<String, HandlerFactory>>,
) -> (JenkinsEventConsumer, Arc<Mutex<FakeStore>>) {
    let store = Arc::new(Mutex::new(FakeStore {
        claims: claims
            .into_iter()
            .map(|claim| Some((record(), claim)))
            .collect(),
        ..Default::default()
    }));
    let shared = store.clone();
    let factory: StoreFactory = Arc::new(move || Box::new(SharedStore(shared.clone())));
    let consumer = JenkinsConsumerFactory::new(config(), factory, handlers, "jenkins-consumer")
        .expect("factory")
        .create()
        .expect("consumer");
    (consumer, store)
}

#[test]
fn consumer_completes_an_observed_delivery() {
    let (mut consumer, store) = consumer_with_claims(vec![delivery()], None);
    assert!(consumer.run_once().unwrap());
    assert!(!consumer.run_once().unwrap());
    let store = store.lock().unwrap();
    assert_eq!(store.upserts, 1);
    assert_eq!(store.completed.len(), 1);
    assert!(store.failed.is_empty());
}

#[derive(Clone, Copy)]
enum HandlerFixture {
    RetryFirstAttempt,
    OtherConsumer,
    OtherEvent,
}

impl JenkinsEventHandler for HandlerFixture {
    fn handle(
        &mut self,
        store: &mut dyn JenkinsStorePort,
        event: &JenkinsEventRecord,
        delivery: &JenkinsDeliveryRecord,
    ) -> Result<ConsumptionReceipt, HandlerError> {
        let (consumer_name, event_id) = match self {
            Self::RetryFirstAttempt if delivery.attempt_count == 1 => {
                return Err(HandlerError::Retryable("controller\nunavailable".into()));
            }
            Self::RetryFirstAttempt => {
                return ObservationJenkinsHandler.handle(store, event, delivery)
            }
            Self::OtherConsumer => ("other", event.event_id.as_str()),
            Self::OtherEvent => (
                delivery.consumer_name.as_str(),
                "123e4567-e89b-42d3-a456-426614174099",
            ),
        };
        ConsumptionReceipt::create(consumer_name, event_id, &"a".repeat(64), None)
            .map_err(HandlerError::Unhandled)
    }
}

impl HandlerFixture {
    fn factories(self) -> BTreeMap<String, HandlerFactory> {
        let factory: HandlerFactory = Arc::new(move || Box::new(self));
        BTreeMap::from([("observation".into(), factory)])
    }
}

#[test]
fn retry_failure_uses_first_lease_and_redelivery_completes_under_its_new_lease() {
    let first = delivery();
    let next_lease = "123e4567-e89b-42d3-a456-426614174010";
    let next = JenkinsDeliveryRecord {
        attempt_count: 2,
        lease_token: Some(next_lease.into()),
        ..first.clone()
    };
    let (mut consumer, store) = consumer_with_claims(
        vec![first.clone(), next],
        Some(HandlerFixture::RetryFirstAttempt.factories()),
    );
    assert!(consumer.run_once().unwrap());
    {
        let store = store.lock().unwrap();
        assert_eq!(
            store.failed,
            [FailedDelivery {
                row: first.delivery_row_id.clone(),
                lease: first.lease_token.unwrap(),
                reason: "controller unavailable".into(),
                retryable: true,
                backoff: Some(consumer.config.backoff_seconds),
                max_backoff: Some(consumer.config.max_backoff_seconds),
            }]
        );
        assert!(store.completed.is_empty());
        assert_eq!(store.upserts, 0);
    }
    assert!(consumer.run_once().unwrap());
    assert!(!consumer.run_once().unwrap());
    let store = store.lock().unwrap();
    let [(row, lease, digest)] = store.completed.as_slice() else {
        panic!("expected exactly one completion")
    };
    assert_eq!(row, &first.delivery_row_id);
    assert_eq!(lease, next_lease);
    let expected_digest = sha256_canonical(&json!({
        "consumer_name": first.consumer_name,
        "event_id": first.event_id,
        "event_sequence": first.event_sequence,
        "payload_sha256": record().payload_sha256,
        "observation_key": "build:42",
    }));
    assert_eq!(digest, &expected_digest);
    assert_eq!(store.upserts, 1);
    assert_eq!(store.failed.len(), 1);
}

#[test]
fn receipt_from_another_event_or_consumer_cannot_complete_the_claim() {
    for handler in [HandlerFixture::OtherConsumer, HandlerFixture::OtherEvent] {
        let claim = delivery();
        let (mut consumer, store) =
            consumer_with_claims(vec![claim.clone()], Some(handler.factories()));
        assert!(consumer.run_once().unwrap());
        let store = store.lock().unwrap();
        assert!(store.completed.is_empty());
        assert_eq!(
            store.failed,
            [FailedDelivery {
                row: claim.delivery_row_id,
                lease: claim.lease_token.unwrap(),
                reason: "invalid_consumption_receipt".into(),
                retryable: false,
                backoff: None,
                max_backoff: None,
            }]
        );
    }
}

struct SharedStore(Arc<Mutex<FakeStore>>);

impl JenkinsStorePort for SharedStore {
    fn owner(&self) -> &str {
        "leonardo"
    }
    fn emit(&mut self, event: &JenkinsEventEmit) -> Result<Value, JenkinsStoreError> {
        self.0.lock().expect("lock").emit(event)
    }
    fn list_events(
        &mut self,
        p: &str,
        a: i64,
        l: i64,
        j: Option<&str>,
        k: Option<crate::events::JenkinsEventKind>,
        c: Option<&str>,
    ) -> Result<Value, JenkinsStoreError> {
        self.0.lock().expect("lock").list_events(p, a, l, j, k, c)
    }
    fn get_event(&mut self, p: &str, e: &str) -> Result<Value, JenkinsStoreError> {
        self.0.lock().expect("lock").get_event(p, e)
    }
    fn list_deliveries(
        &mut self,
        p: &str,
        c: Option<&str>,
        s: Option<&str>,
        a: i64,
        ac: Option<&str>,
        l: i64,
    ) -> Result<Value, JenkinsStoreError> {
        self.0
            .lock()
            .expect("lock")
            .list_deliveries(p, c, s, a, ac, l)
    }
    fn claim_next(
        &mut self,
        names: &[String],
        worker: &str,
        lease: Option<i64>,
    ) -> Result<Option<(JenkinsEventRecord, JenkinsDeliveryRecord)>, JenkinsStoreError> {
        self.0
            .lock()
            .expect("lock")
            .claim_next(names, worker, lease)
    }
    fn renew_lease(
        &mut self,
        row: &str,
        token: &str,
        lease: Option<i64>,
    ) -> Result<bool, JenkinsStoreError> {
        self.0.lock().expect("lock").renew_lease(row, token, lease)
    }
    fn complete_delivery(
        &mut self,
        row: &str,
        token: &str,
        digest: &str,
    ) -> Result<bool, JenkinsStoreError> {
        self.0
            .lock()
            .expect("lock")
            .complete_delivery(row, token, digest)
    }
    fn fail_delivery(
        &mut self,
        row: &str,
        token: &str,
        error: &str,
        retryable: bool,
        b: Option<i64>,
        m: Option<i64>,
    ) -> Result<Option<String>, JenkinsStoreError> {
        self.0
            .lock()
            .expect("lock")
            .fail_delivery(row, token, error, retryable, b, m)
    }
    fn upsert_observation(
        &mut self,
        event: &JenkinsEventRecord,
    ) -> Result<Value, JenkinsStoreError> {
        self.0.lock().expect("lock").upsert_observation(event)
    }
    fn get_observation(
        &mut self,
        p: &str,
        i: &str,
        j: &str,
        k: &str,
    ) -> Result<Option<Value>, JenkinsStoreError> {
        self.0.lock().expect("lock").get_observation(p, i, j, k)
    }
    fn listen(&mut self) -> Result<Box<dyn JenkinsListener>, JenkinsStoreError> {
        Ok(Box::new(FakeListener))
    }
}
