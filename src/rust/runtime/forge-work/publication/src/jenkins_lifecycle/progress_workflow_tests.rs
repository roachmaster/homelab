use super::*;
use crate::publication::durable_files::durable_json;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use uuid::Uuid;

const ACTION: &str = "77000000-0000-4000-8000-000000000001";
const OLD: &str = "77000000-0000-4000-8000-000000000002";
const V4_GATE: &str = "forge-sdlc-jenkins-v4:main";
const REVIEW_GATE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Fixture {
    root: PathBuf,
    directory: PathBuf,
    clock: Arc<StdMutex<f64>>,
    store: Arc<StdMutex<FakeStore>>,
    producer: LifecycleProducer,
}

impl Fixture {
    fn new(build: bool) -> Self {
        let root = std::env::temp_dir().join(format!("forge-progress-{}", Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let directory = root.join("actions").join(ACTION);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::create_dir(root.join("results")).unwrap();
        durable_json(
            &directory.join("native-binding.json"),
            &json!({
                "request": {
                    "action_id":ACTION, "project_alias":"homelab",
                    "candidate_commit":"a".repeat(40), "gate_manifest_sha256":V4_GATE,
                },
                "native_gate_manifest_sha256":REVIEW_GATE,
            }),
            0o600,
        )
        .unwrap();
        let store = Arc::new(StdMutex::new(FakeStore::default()));
        let clock = Arc::new(StdMutex::new(1_900_000_000.0));
        let now = clock.clone();
        let producer = LifecycleProducer::new(
            Box::new(SharedStore(store.clone())),
            delivery_config(&root),
            None,
            Some(Box::new(move || *now.lock().unwrap())),
            effective_uid(),
        );
        let fixture = Self {
            root,
            directory,
            clock,
            store,
            producer,
        };
        fixture.journal(build);
        fixture
    }

    fn journal(&self, built: bool) {
        let mut journal = json!({"jenkins_instance":"primary","queue_id":7});
        if built {
            journal["build_number"] = json!(42);
        }
        durable_json(&self.directory.join("jenkins.json"), &journal, 0o600).unwrap();
    }

    fn path(&self) -> PathBuf {
        self.root
            .join("results")
            .join(format!("{ACTION}.progress.jsonl"))
    }

    fn append(&self, raw: &[u8]) {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(self.path())
            .unwrap();
        file.write_all(raw).unwrap();
        file.sync_all().unwrap();
    }

    fn line(&self, payload: &Value) {
        let mut raw = serde_json::to_vec(payload).unwrap();
        raw.push(b'\n');
        self.append(&raw);
    }

    fn header(&self, gate: &str) {
        self.line(&json!({"action_id":ACTION,"gate_manifest_sha256":gate}));
    }

    fn stage(&self, kind: &str, num: i64, rc: Value) {
        self.line(&json!({
            "action_id":ACTION,"gate_manifest_sha256":V4_GATE,"kind":kind,
            "index":num,"rc":rc,"elapsed_ms":11,"monotonic_ms":12,
        }));
    }

    fn tick(&mut self, observation: Value) {
        assert!(self
            .producer
            .process_action(ACTION, None, Some(observation)));
    }

    fn building(&mut self) {
        self.tick(json!({"status":"verifying","receipt":{"queue_id":7,"build_number":42}}));
    }

    fn stage_events(&self, kind: &str) -> Vec<JenkinsEventEmit> {
        self.store
            .lock()
            .unwrap()
            .emitted
            .iter()
            .filter(|event| event.event_kind.value() == kind)
            .cloned()
            .collect()
    }

    fn progress(&self) -> Value {
        Value::Object(
            read_json_file(&self.directory.join("progress-state.json")).unwrap_or_default(),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn scoped_progress_uses_the_frozen_transport_gate_and_waits_for_complete_lines() {
    let mut fixture = Fixture::new(true);
    fixture.header(V4_GATE);
    let mut partial =
        json!({"action_id":ACTION,"gate_manifest_sha256":V4_GATE,"kind":"stage_started","index":0})
            .to_string()
            .into_bytes();
    fixture.append(&partial[..partial.len() - 1]);
    fixture.building();
    assert!(fixture.stage_events("stage_started").is_empty());
    let offset = fixture.progress()["offset"].as_i64().unwrap_or(0);
    assert!(offset > 0);

    partial.push(b'\n');
    fixture.append(&partial[partial.len() - 2..]);
    fixture.building();
    let emitted = fixture.stage_events("stage_started");
    assert_eq!(emitted.len(), 1);
    assert_eq!(
        emitted[0].delivery_id,
        producer_stage_delivery_id(ACTION, "stage_started", 0)
    );
    assert_eq!(emitted[0].build_number, Some(42));
    assert!(fixture.progress()["offset"].as_i64().unwrap() > offset);

    std::fs::rename(fixture.path(), fixture.root.join("retired-progress")).unwrap();
    fixture.header(V4_GATE);
    fixture.stage("stage_started", 0, Value::Null);
    fixture.stage("stage_started", 1, Value::Null);
    fixture.building();
    let events = fixture.stage_events("stage_started");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].stage_name.as_deref(), Some("check_1"));
}

#[test]
fn progress_requires_a_complete_first_line_bound_to_this_action_and_gate() {
    let mut fixture = Fixture::new(true);
    fixture.stage("stage_started", 0, Value::Null);
    fixture.building();
    assert!(fixture.stage_events("stage_started").is_empty());

    std::fs::remove_file(fixture.path()).unwrap();
    fixture.header(REVIEW_GATE);
    fixture.stage("stage_started", 0, Value::Null);
    fixture.building();
    assert!(fixture.stage_events("stage_started").is_empty());

    std::fs::remove_file(fixture.path()).unwrap();
    fixture.line(&json!({"action_id":OLD,"gate_manifest_sha256":V4_GATE}));
    fixture.stage("stage_started", 0, Value::Null);
    fixture.building();
    assert!(fixture.stage_events("stage_started").is_empty());

    std::fs::remove_file(fixture.path()).unwrap();
    fixture.header(V4_GATE);
    fixture.line(&json!({"action_id":ACTION,"gate_manifest_sha256":REVIEW_GATE,"kind":"stage_started","index":0}));
    fixture.line(
        &json!({"action_id":OLD,"gate_manifest_sha256":V4_GATE,"kind":"stage_started","index":1}),
    );
    fixture.building();
    assert!(fixture.stage_events("stage_started").is_empty());
}

#[test]
fn queued_progress_waits_for_the_build_number_and_preserves_first_seen_time() {
    let mut fixture = Fixture::new(false);
    // Legacy stored bindings used the native gate digest as their only header identity.
    let mut binding = read_json_file(&fixture.directory.join("native-binding.json")).unwrap();
    binding
        .get_mut("request")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("gate_manifest_sha256");
    durable_json(
        &fixture.directory.join("native-binding.json"),
        &Value::Object(binding),
        0o600,
    )
    .unwrap();
    fixture.header(REVIEW_GATE);
    fixture.line(&json!({"action_id":ACTION,"kind":"stage_started","index":0}));
    fixture.tick(json!({"status":"verifying","receipt":{"queue_id":7}}));
    let offset = fixture.progress()["offset"].as_i64().unwrap();
    assert!(offset < std::fs::metadata(fixture.path()).unwrap().len() as i64);
    assert!(fixture.stage_events("stage_started").is_empty());

    *fixture.clock.lock().unwrap() += 5.0;
    fixture.journal(true);
    fixture.building();
    let events = fixture.stage_events("stage_started");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].occurred_at, iso_from_epoch(1_900_000_000.0));
    assert_eq!(events[0].build_number, Some(42));
    fixture.building();
    assert_eq!(fixture.stage_events("stage_started").len(), 1);
}

#[test]
fn terminal_receipt_resolves_progress_proof_and_suppresses_conflicting_completions() {
    let mut fixture = Fixture::new(true);
    fixture.header(V4_GATE);
    for index in [0, 1, 3] {
        fixture.stage("stage_started", index, Value::Null);
    }
    for (index, rc) in [
        (0, json!(0)),
        (1, json!(2)),
        (4, Value::Null),
        (5, json!(0)),
    ] {
        fixture.stage("stage_completed", index, rc);
    }
    fixture.building();
    assert!(fixture.stage_events("stage_completed").is_empty());
    assert_eq!(fixture.stage_events("stage_started").len(), 3);
    *fixture.clock.lock().unwrap() += 10.0;

    let terminal = json!({
        "status":"failed",
        "receipt":{"queue_id":7,"build_number":42,"jenkins_result":"FAILURE","stages":[
            {"name":"check_0","returncode":0}, {"name":"check_1","status":"passed"},
            {"name":"check_2","status":"failed"},{"name":"check_3","returncode":124},
            {"name":"check_4","returncode":0},
        ]},
    });
    fixture.tick(terminal.clone());
    let stages = fixture.stage_events("stage_completed");
    assert_eq!(
        stages
            .iter()
            .map(|event| event.stage_name.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["check_0", "check_2", "check_3", "check_4"]
    );
    assert!(!stages[0].backfilled);
    assert!(stages[1].reconciled);
    assert!(stages[2].completion_time_estimated);
    assert_eq!(
        stages[2].started_at.as_deref(),
        Some(iso_from_epoch(1_900_000_000.0).as_str())
    );
    assert!(stages[3].backfilled);
    assert_eq!(stages[2].stage_status.as_ref().unwrap().value(), "aborted");

    let decisions = read_json_file(&fixture.directory.join("reconciliation.json")).unwrap();
    assert_eq!(decisions["1"]["outcome"], "suppressed_conflict");
    assert_eq!(decisions["1"]["receipt_status"], "success");
    assert_eq!(decisions["1"]["progress_status"], "failure");
    assert_eq!(decisions["5"]["outcome"], "suppressed_conflict");
    fixture.tick(terminal);
    assert_eq!(fixture.stage_events("stage_completed").len(), 4);
}
