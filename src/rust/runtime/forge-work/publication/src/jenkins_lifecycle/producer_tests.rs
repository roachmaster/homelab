use super::producer_history::{read_history, read_json_file};
use super::*;
use crate::publication::trusted_delivery::DeliveryConfig;
use forge_ci_common::events::{
    JenkinsBuildResult, JenkinsEventEmit, JenkinsEventKind, JenkinsEventRecord,
};
use forge_ci_common::store::{JenkinsListener, JenkinsStoreError, JenkinsStorePort};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex as StdMutex};

#[test]
fn iso_epoch_roundtrip_matches_python_iso() {
    assert_eq!(iso_from_epoch(0.0), "1970-01-01T00:00:00Z");
    assert_eq!(
        iso_from_epoch(1_764_000_000.5),
        "2025-11-24T16:00:00.500000Z"
    );
    let parsed = parse_iso_epoch(Some(&json!("2025-11-24T16:00:00.500000Z")));
    assert_eq!(parsed, Some(1_764_000_000.5));
    let parsed = parse_iso_epoch(Some(&json!("2025-11-24T16:00:00Z")));
    assert_eq!(parsed, Some(1_764_000_000.0));
    assert_eq!(parse_iso_epoch(Some(&json!("not-a-date"))), None);
    assert_eq!(map_build_result(Some(&json!(" success "))), Some("success"));
    assert_eq!(map_build_result(Some(&json!("NOPE"))), None);
    assert_eq!(map_stage_status(0), "success");
    assert_eq!(map_stage_status(124), "aborted");
    assert_eq!(map_stage_status(2), "failure");
}

struct FakeListener;
impl JenkinsListener for FakeListener {
    fn wait_for_signal(&mut self, _timeout: f64, _stop: Option<&AtomicBool>) -> bool {
        false
    }
}

#[derive(Default)]
struct FakeStore {
    emitted: Vec<JenkinsEventEmit>,
}

impl JenkinsStorePort for FakeStore {
    fn owner(&self) -> &str {
        "leonardo"
    }
    fn emit(&mut self, event: &JenkinsEventEmit) -> Result<Value, JenkinsStoreError> {
        self.emitted.push(event.clone());
        Ok(json!({"payload_sha256": event.payload_sha256()}))
    }
    fn list_events(
        &mut self,
        _p: &str,
        _a: i64,
        _l: i64,
        _j: Option<&str>,
        _k: Option<JenkinsEventKind>,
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
        _n: &[String],
        _w: &str,
        _l: Option<i64>,
    ) -> Result<
        Option<(
            JenkinsEventRecord,
            forge_ci_common::events::JenkinsDeliveryRecord,
        )>,
        JenkinsStoreError,
    > {
        unreachable!()
    }
    fn renew_lease(
        &mut self,
        _r: &str,
        _t: &str,
        _l: Option<i64>,
    ) -> Result<bool, JenkinsStoreError> {
        unreachable!()
    }
    fn complete_delivery(
        &mut self,
        _r: &str,
        _t: &str,
        _d: &str,
    ) -> Result<bool, JenkinsStoreError> {
        unreachable!()
    }
    fn fail_delivery(
        &mut self,
        _r: &str,
        _t: &str,
        _e: &str,
        _retry: bool,
        _b: Option<i64>,
        _m: Option<i64>,
    ) -> Result<Option<String>, JenkinsStoreError> {
        unreachable!()
    }
    fn upsert_observation(&mut self, _e: &JenkinsEventRecord) -> Result<Value, JenkinsStoreError> {
        unreachable!()
    }
    fn get_observation(
        &mut self,
        _p: &str,
        _i: &str,
        _j: &str,
        _k: &str,
    ) -> Result<Option<Value>, JenkinsStoreError> {
        unreachable!()
    }
    fn listen(&mut self) -> Result<Box<dyn JenkinsListener>, JenkinsStoreError> {
        Ok(Box::new(FakeListener))
    }
}

struct SharedStore(Arc<StdMutex<FakeStore>>);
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
        k: Option<JenkinsEventKind>,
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
        n: &[String],
        w: &str,
        l: Option<i64>,
    ) -> Result<
        Option<(
            JenkinsEventRecord,
            forge_ci_common::events::JenkinsDeliveryRecord,
        )>,
        JenkinsStoreError,
    > {
        self.0.lock().expect("lock").claim_next(n, w, l)
    }
    fn renew_lease(&mut self, r: &str, t: &str, l: Option<i64>) -> Result<bool, JenkinsStoreError> {
        self.0.lock().expect("lock").renew_lease(r, t, l)
    }
    fn complete_delivery(&mut self, r: &str, t: &str, d: &str) -> Result<bool, JenkinsStoreError> {
        self.0.lock().expect("lock").complete_delivery(r, t, d)
    }
    fn fail_delivery(
        &mut self,
        r: &str,
        t: &str,
        e: &str,
        retry: bool,
        b: Option<i64>,
        m: Option<i64>,
    ) -> Result<Option<String>, JenkinsStoreError> {
        self.0
            .lock()
            .expect("lock")
            .fail_delivery(r, t, e, retry, b, m)
    }
    fn upsert_observation(&mut self, e: &JenkinsEventRecord) -> Result<Value, JenkinsStoreError> {
        self.0.lock().expect("lock").upsert_observation(e)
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

fn delivery_config(root: &Path) -> DeliveryConfig {
    DeliveryConfig {
        owner: "leonardo".to_string(),
        worker_id: "publication-1".to_string(),
        database: json!({}),
        projects: BTreeMap::new(),
        state_root: root.to_path_buf(),
        spool_root: root.join("spool"),
        results_root: root.join("results"),
        github_config_dir: root.join("github"),
        jenkins_binary: root.join("jenkins-cli"),
        jenkins_binary_sha256: "a".repeat(64),
        jenkins_config: root.join("jenkins.json"),
        verifier: root.join("verify.py"),
        policy_path: None,
        policy_sha256: None,
        verifier_sha256: None,
        jenkins_job: "forge-native-candidate".to_string(),
        verification_profile: "exact-candidate".to_string(),
        jenkins_instance: Some("primary".to_string()),
        ci_service: None,
    }
}

#[test]
fn producer_walks_the_lifecycle_and_emits_each_transition() {
    let root = std::env::temp_dir().join(format!("forge-producer-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let action_id = "123e4567-e89b-42d3-a456-426614174000";
    let directory = root.join("actions").join(action_id);
    std::fs::create_dir_all(&directory).expect("dirs");
    std::fs::create_dir_all(root.join("results")).expect("results");
    std::fs::write(
        directory.join("native-binding.json"),
        json!({
            "request": {
                "action_id": action_id,
                "project_alias": "homelab",
                "candidate_commit": "a".repeat(40)
            },
            "native_gate_manifest_sha256": "b".repeat(64)
        })
        .to_string(),
    )
    .expect("binding");
    std::fs::write(
        directory.join("jenkins.json"),
        json!({"jenkins_instance": "primary", "queue_id": 7}).to_string(),
    )
    .expect("journal");

    let store = Arc::new(StdMutex::new(FakeStore::default()));
    let mut producer = LifecycleProducer::new(
        Box::new(SharedStore(store.clone())),
        delivery_config(&root),
        None,
        Some(Box::new(|| 1_900_000_000.0)),
        effective_uid(),
    );

    // Queued observation: history anchors at submitted, advances to
    // queued, and the drain emits build_queued.
    assert!(producer.process_action(
        action_id,
        None,
        Some(json!({"status": "verifying", "receipt": {"queue_id": 7}})),
    ));
    // Building observation (journal learns the build number).
    std::fs::write(
        directory.join("jenkins.json"),
        json!({"jenkins_instance": "primary", "queue_id": 7, "build_number": 42}).to_string(),
    )
    .expect("journal 2");
    assert!(producer.process_action(
        action_id,
        None,
        Some(json!({"status": "verifying", "receipt": {"queue_id": 7, "build_number": 42}})),
    ));
    // Terminal observation: finished + reconciliation + completed.
    assert!(producer.process_action(
        action_id,
        None,
        Some(json!({
            "status": "passed",
            "receipt": {"queue_id": 7, "build_number": 42, "jenkins_result": "SUCCESS", "stages": []}
        })),
    ));

    let emitted = &store.lock().expect("lock").emitted;
    let kinds: Vec<&str> = emitted
        .iter()
        .map(|event| event.event_kind.value())
        .collect();
    assert_eq!(kinds, ["build_queued", "build_started", "build_completed"]);
    assert_eq!(emitted[0].delivery_id, format!("{action_id}:build_queued"));
    assert_eq!(emitted[2].build_result, Some(JenkinsBuildResult::Success));
    let history = read_history(&directory);
    let states: Vec<&str> = history
        .iter()
        .filter_map(|record| record.get("state").and_then(Value::as_str))
        .collect();
    assert_eq!(states, ["submitted", "queued", "building", "finished"]);
    let emitted_file = read_json_file(&directory.join(EMITTED_FILE)).expect("emitted");
    assert_eq!(emitted_file.len(), 3);
    let _ = std::fs::remove_dir_all(&root);
}

#[path = "progress_workflow_tests.rs"]
mod progress_workflow;
