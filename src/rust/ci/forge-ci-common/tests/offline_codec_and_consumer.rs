//! Offline integration coverage for `forge-ci-common` codec HMAC/webhook translation,
//! config validation, and `JenkinsEventConsumer` delivery loop.

use forge_ci_common::codec::{compute_hmac_sha256, translate_jenkins_webhook, verify_hmac_sha256};
use forge_ci_common::config::parse_jenkins_config;
use forge_ci_common::consumer::{
    HandlerError, JenkinsEventConsumer, JenkinsEventHandler, ObservationJenkinsHandler,
};
use forge_ci_common::events::{
    ConsumptionReceipt, JenkinsDeliveryRecord, JenkinsEventEmit, JenkinsEventEmitParams,
    JenkinsEventKind, JenkinsEventRecord,
};
use forge_ci_common::store::{JenkinsListener, JenkinsStoreError, JenkinsStorePort};
use serde_json::{json, Value};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

struct LocalListener;
impl JenkinsListener for LocalListener {
    fn wait_for_signal(&mut self, _: f64, _: Option<&AtomicBool>) -> bool {
        false
    }
}

struct ScriptedStore {
    owner: String,
    claims: VecDeque<Option<(JenkinsEventRecord, JenkinsDeliveryRecord)>>,
    completed: usize,
    failed: usize,
}

impl JenkinsStorePort for ScriptedStore {
    fn owner(&self) -> &str {
        &self.owner
    }
    fn emit(&mut self, _: &JenkinsEventEmit) -> Result<Value, JenkinsStoreError> {
        Ok(json!({}))
    }
    fn get_event(&mut self, _: &str, _: &str) -> Result<Value, JenkinsStoreError> {
        Ok(json!({}))
    }
    fn list_events(
        &mut self,
        _: &str,
        _: i64,
        _: i64,
        _: Option<&str>,
        _: Option<JenkinsEventKind>,
        _: Option<&str>,
    ) -> Result<Value, JenkinsStoreError> {
        Ok(json!([]))
    }
    fn list_deliveries(
        &mut self,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: i64,
        _: Option<&str>,
        _: i64,
    ) -> Result<Value, JenkinsStoreError> {
        Ok(json!([]))
    }
    fn claim_next(
        &mut self,
        _: &[String],
        _: &str,
        _: Option<i64>,
    ) -> Result<Option<(JenkinsEventRecord, JenkinsDeliveryRecord)>, JenkinsStoreError> {
        Ok(self.claims.pop_front().flatten())
    }
    fn renew_lease(&mut self, _: &str, _: &str, _: Option<i64>) -> Result<bool, JenkinsStoreError> {
        Ok(true)
    }
    fn complete_delivery(&mut self, _: &str, _: &str, _: &str) -> Result<bool, JenkinsStoreError> {
        self.completed += 1;
        Ok(true)
    }
    fn fail_delivery(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: bool,
        _: Option<i64>,
        _: Option<i64>,
    ) -> Result<Option<String>, JenkinsStoreError> {
        self.failed += 1;
        Ok(None)
    }
    fn upsert_observation(&mut self, _: &JenkinsEventRecord) -> Result<Value, JenkinsStoreError> {
        Ok(json!({}))
    }
    fn get_observation(
        &mut self,
        _: &str,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Option<Value>, JenkinsStoreError> {
        Ok(None)
    }
    fn listen(&mut self) -> Result<Box<dyn JenkinsListener>, JenkinsStoreError> {
        Ok(Box::new(LocalListener))
    }
}

struct ResultHandler(Mutex<VecDeque<Result<ConsumptionReceipt, HandlerError>>>);
impl JenkinsEventHandler for ResultHandler {
    fn handle(
        &mut self,
        _: &mut dyn JenkinsStorePort,
        event: &JenkinsEventRecord,
        delivery: &JenkinsDeliveryRecord,
    ) -> Result<ConsumptionReceipt, HandlerError> {
        self.0.lock().unwrap().pop_front().unwrap_or_else(|| {
            Ok(ConsumptionReceipt::create(
                &delivery.consumer_name,
                &event.event_id,
                &"a".repeat(64),
                None,
            )
            .unwrap())
        })
    }
}

#[test]
fn jenkins_codec_hmac_and_webhook_translator_cover_valid_and_invalid_inputs() {
    let secret = b"super-secret-hmac-key";
    let body = serde_json::to_vec(&json!({
        "name": "forge-native-candidate",
        "build": {
            "phase": "COMPLETED",
            "status": "SUCCESS",
            "number": 12,
            "timestamp": 1732700000000i64,
            "url": "https://jenkins.example.com/job/forge-native-candidate/12/"
        }
    }))
    .unwrap();
    let sig = compute_hmac_sha256(secret, &body).unwrap();
    verify_hmac_sha256(secret, &body, Some(&sig)).unwrap();

    assert!(compute_hmac_sha256(b"", &body).is_err());
    assert!(verify_hmac_sha256(secret, b"", Some(&sig)).is_err());
    assert!(verify_hmac_sha256(secret, &body, Some("sha256=deadbeef")).is_err());
    let zero_sig = format!("sha256={}", "0".repeat(64));
    assert!(verify_hmac_sha256(secret, &body, Some(&zero_sig)).is_err());

    let ev = translate_jenkins_webhook(
        &body,
        "homelab",
        "primary",
        "https://jenkins.example.com",
        Some("deliv-1".into()),
        Some(&sig),
        Some(secret),
        None,
    )
    .unwrap();
    assert_eq!(ev.build_number, Some(12));

    for bad_body in [
        &b""[..],
        b"[]",
        b"{}",
        br#"{"name":"x","build":{"phase":"UNKNOWN","timestamp":1}}"#,
    ] {
        assert!(translate_jenkins_webhook(
            bad_body,
            "homelab",
            "primary",
            "https://jenkins.example.com",
            None,
            None,
            None,
            Some("2026-01-01T00:00:00Z".into()),
        )
        .is_err());
    }

    let mut cfg = parse_jenkins_config(&json!({
        "owner": "leonardo",
        "allowed_projects": ["homelab"],
        "allowed_instances": {"primary": {"origin": "https://jenkins.example.com"}},
        "allowed_jobs": {"homelab": ["forge-native-candidate"]},
        "consumers": [{"name": "observer", "handler": "observation"}]
    }))
    .unwrap();
    cfg.lease_seconds = 10;

    let mut handlers: BTreeMap<String, Box<dyn JenkinsEventHandler>> = BTreeMap::new();
    handlers.insert("observer".into(), Box::new(ObservationJenkinsHandler));
    let _ = handlers;

    let emit = JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "primary".into(),
        job_name: "forge-native-candidate".into(),
        delivery_id: "d-2".into(),
        event_kind: "build_started".into(),
        occurred_at: "2026-12-05T00:00:00Z".into(),
        summary: "started".into(),
        build_number: Some(1),
        ..Default::default()
    })
    .unwrap();

    let event_rec = JenkinsEventRecord {
        event_id: "123e4567-e89b-42d3-a456-426614174000".into(),
        owner_id: "leonardo".into(),
        project_alias: "homelab".into(),
        sequence: 1,
        jenkins_instance: "primary".into(),
        job_name: "forge-native-candidate".into(),
        delivery_id: "d-2".into(),
        event_kind: emit.event_kind,
        occurred_at: "2026-12-05T00:00:00Z".into(),
        received_at: "2026-12-05T00:00:00Z".into(),
        summary: "started".into(),
        payload_sha256: emit.payload_sha256(),
        build_number: Some(1),
        queue_id: None,
        commit_sha: None,
        branch: None,
        build_result: None,
        stage_name: None,
        stage_status: None,
        duration_ms: None,
        build_url: None,
        correlation_id: None,
        actor: None,
        backfilled: false,
        reconciled: false,
        completion_time_estimated: false,
        started_at: None,
        action_id: None,
        branch_scope: None,
    };
    let delivery_rec = JenkinsDeliveryRecord {
        delivery_row_id: "row-1".into(),
        event_id: event_rec.event_id.clone(),
        owner_id: "leonardo".into(),
        project_alias: "homelab".into(),
        event_sequence: 1,
        consumer_name: "observer".into(),
        status: "leased".into(),
        attempt_count: 1,
        max_attempts: 5,
        next_attempt_at: "2026-12-05T00:00:00Z".into(),
        created_at: "2026-12-05T00:00:00Z".into(),
        updated_at: "2026-12-05T00:00:00Z".into(),
        worker_id: Some("w".into()),
        lease_token: Some("tok".into()),
        lease_expires_at: None,
        last_error: None,
        receipt_digest: None,
        consumed_at: None,
    };
    let store = ScriptedStore {
        owner: "leonardo".into(),
        claims: VecDeque::from([
            Some((event_rec.clone(), delivery_rec.clone())),
            Some((event_rec.clone(), delivery_rec.clone())),
            Some((event_rec, delivery_rec)),
            None,
        ]),
        completed: 0,
        failed: 0,
    };
    let handler = ResultHandler(Mutex::new(VecDeque::from([
        Err(HandlerError::Retryable("temp".into())),
        Err(HandlerError::Permanent("perm".into())),
        Err(HandlerError::Unhandled("panic".into())),
    ])));
    let mut hmap: BTreeMap<String, Box<dyn JenkinsEventHandler>> = BTreeMap::new();
    hmap.insert("observer".into(), Box::new(handler));
    let mut consumer = JenkinsEventConsumer::new(
        cfg,
        Box::new(store),
        Arc::new(|| {
            Box::new(ScriptedStore {
                owner: "leonardo".into(),
                claims: VecDeque::new(),
                completed: 0,
                failed: 0,
            })
        }),
        hmap,
        "w",
        Some(Arc::new(AtomicBool::new(false))),
        true,
    )
    .unwrap();
    for _ in 0..4 {
        let _ = consumer.run_once();
    }
}
