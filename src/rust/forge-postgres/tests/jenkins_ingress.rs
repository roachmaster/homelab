//! Native Jenkins ingress through the actual restricted PostgreSQL store.
#![cfg(feature = "test-support")]
use forge_jenkins::{
    config::parse_jenkins_config,
    events::{JenkinsEventEmit, JenkinsEventEmitParams},
    store::{JenkinsStoreError, JenkinsStorePort},
};
use forge_postgres::{
    jenkins_store_adapter::PgJenkinsStore,
    pg_fixture::{pg16_available, DisposablePostgresCluster},
    PgConfig,
};
use serde_json::json;
use uuid::Uuid;
struct Fixture {
    cluster: DisposablePostgresCluster,
    runtime: tokio::runtime::Runtime,
    store: PgJenkinsStore,
}
impl Fixture {
    fn start() -> Option<Self> {
        Self::start_with_consumers(&["observer"])
    }

    fn start_with_consumers(names: &[&str]) -> Option<Self> {
        if !pg16_available() {
            return None;
        }
        let cluster = DisposablePostgresCluster::start().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let consumers: Vec<_> = names
            .iter()
            .map(|name| json!({"name":name,"handler":"observation","max_attempts":2}))
            .collect();
        let config = parse_jenkins_config(&json!({
            "owner":"fixture","allowed_projects":["homelab"],
            "allowed_instances":{"primary":{"origin":"https://jenkins.example.com"}},
            "allowed_jobs":{"homelab":["forge-native-candidate"]},
            "consumers":consumers
        }))
        .unwrap();
        let pg = PgConfig {
            host: cluster.root.display().to_string(),
            user: "forge_agent".into(),
            ..PgConfig::new("fixture")
        };
        let store = PgJenkinsStore::new(config, pg);
        Some(Self {
            cluster,
            runtime,
            store,
        })
    }
    fn admin(&self, sql: &str) {
        self.runtime
            .block_on(self.cluster.admin_exec(&[sql], false))
            .unwrap();
    }
}

#[test]
fn delivery_pages_keep_all_consumers_at_the_same_event_sequence() {
    let Some(mut fixture) = Fixture::start_with_consumers(&["observer", "reviewer"]) else {
        return;
    };
    let first = fixture.store.emit(&event("page-a", true)).unwrap();
    let mut next = event("page-b", true);
    next.build_number = Some(163);
    next.commit_sha = Some("b".repeat(40));
    let second = fixture.store.emit(&next).unwrap();

    let project = "homelab";
    let mut sequence = 0;
    let mut consumer = None;
    for (expected_seq, expected_name, expected_event) in [
        (1, "observer", &first["event_id"]),
        (1, "reviewer", &first["event_id"]),
        (2, "observer", &second["event_id"]),
        (2, "reviewer", &second["event_id"]),
    ] {
        let page = fixture
            .store
            .list_deliveries(
                project,
                None,
                Some("pending"),
                sequence,
                consumer.as_deref(),
                1,
            )
            .unwrap();
        let [delivery] = page["deliveries"].as_array().unwrap().as_slice() else {
            panic!("page must contain exactly one delivery");
        };
        assert_eq!(&delivery["event_id"], expected_event);
        assert_eq!(delivery["event_sequence"], expected_seq);
        assert_eq!(delivery["consumer_name"], expected_name);
        assert!(delivery.get("lease_token").is_none());
        assert_eq!(
            page["has_more"],
            expected_seq == 1 || expected_name == "observer"
        );
        sequence = page["next_after_sequence"].as_i64().unwrap();
        consumer = page["next_after_consumer"].as_str().map(str::to_owned);
    }
    let empty = fixture
        .store
        .list_deliveries(project, None, None, sequence, consumer.as_deref(), 1)
        .unwrap();
    assert_eq!(empty["deliveries"], json!([]));
    assert_eq!(empty["next_after_sequence"], 2);
    assert_eq!(empty["next_after_consumer"], "reviewer");
    let filtered = fixture
        .store
        .list_events(
            project,
            0,
            10,
            Some("forge-native-candidate"),
            Some(forge_jenkins::events::JenkinsEventKind::StageCompleted),
            next.commit_sha.as_deref(),
        )
        .unwrap();
    let [record] = filtered["events"].as_array().unwrap().as_slice() else {
        panic!("only the exact source should match");
    };
    assert_eq!(record["event_id"], second["event_id"]);
    assert_eq!(filtered["next_after_sequence"], 2);
}
fn event(id: &str, completed: bool) -> JenkinsEventEmit {
    JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: "homelab".into(),
        jenkins_instance: "primary".into(),
        job_name: "forge-native-candidate".into(),
        delivery_id: id.into(),
        event_kind: if completed {
            "stage_completed"
        } else {
            "stage_started"
        }
        .into(),
        occurred_at: if completed {
            "2026-11-28T20:00:02.123456Z"
        } else {
            "2026-11-28T20:00:00Z"
        }
        .into(),
        summary: "Native fixture stage".into(),
        build_number: Some(162),
        queue_id: Some(3_000_000_000),
        commit_sha: Some("a".repeat(40)),
        branch: Some("main".into()),
        stage_name: Some("fmt-check".into()),
        stage_status: completed.then(|| "success".into()),
        duration_ms: completed.then_some(2123),
        build_url: Some("https://jenkins.example.com/job/forge-native-candidate/162/".into()),
        correlation_id: Some("native-stage-fixture".into()),
        completion_time_estimated: completed,
        started_at: completed.then(|| "2026-11-28T20:00:00Z".into()),
        action_id: Some("0c99ea7a-40e5-46c5-b5f6-f0e7e152c995".into()),
        branch_scope: Some("main".into()),
        ..Default::default()
    })
    .unwrap()
}
#[test]
fn stage_emit_replay_and_observation_preserve_native_identity() {
    let Some(mut f) = Fixture::start() else {
        return;
    };
    let started = event("stage-started", false);
    let completed = event("stage-completed", true);
    let first = f.store.emit(&started).unwrap();
    assert_eq!(first["deduplicated"], false);
    assert_eq!(first["deliveries_queued"], 1);
    let duplicate = f.store.emit(&started).unwrap();
    assert_eq!(duplicate["deduplicated"], true);
    assert_eq!(duplicate["event_id"], first["event_id"]);
    assert_eq!(duplicate["deliveries_queued"], 1);
    let mut changed = started.clone();
    changed.summary = "Changed semantic event".into();
    assert!(matches!(
        f.store.emit(&changed),
        Err(JenkinsStoreError::Rejected { status: 409, .. })
    ));
    let second = f.store.emit(&completed).unwrap();
    assert_eq!(
        second["sequence"].as_i64(),
        Some(first["sequence"].as_i64().unwrap() + 1)
    );
    let get = f
        .store
        .get_event("homelab", second["event_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(get["event"]["build_number"], 162);
    assert_eq!(get["event"]["queue_id"], 3_000_000_000_i64);
    assert_eq!(get["event"]["duration_ms"], 2123);
    assert_eq!(
        get["event"]["started_at"],
        completed.started_at.clone().unwrap()
    );
    assert_eq!(
        get["event"]["action_id"],
        completed.action_id.clone().unwrap()
    );
    assert_eq!(get["deliveries"].as_array().unwrap().len(), 1);
    let list = f
        .store
        .list_events("homelab", 0, 1, None, None, None)
        .unwrap();
    assert_eq!(list["has_more"], true);
    assert_eq!(list["events"].as_array().unwrap().len(), 1);
    let (old, _) = f
        .store
        .claim_next(&["observer".into()], "fixture-worker", None)
        .unwrap()
        .unwrap();
    assert_eq!(old.event_id, first["event_id"]);
    assert_eq!(f.store.upsert_observation(&old).unwrap()["applied"], true);
    let (current, _) = f
        .store
        .claim_next(&["observer".into()], "fixture-worker", None)
        .unwrap()
        .unwrap();
    assert_eq!(current.event_id, second["event_id"]);
    assert_eq!(
        f.store.upsert_observation(&current).unwrap()["applied"],
        true
    );
    assert_eq!(f.store.upsert_observation(&old).unwrap()["applied"], false);
    let projected = f
        .store
        .get_observation(
            "homelab",
            "primary",
            "forge-native-candidate",
            &current.observation_key(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(projected["last_event_id"], second["event_id"]);
    assert_eq!(projected["duration_ms"], 2123);
    assert_eq!(projected["stage_status"], "success");
}
#[test]
fn delivery_retry_and_completion_keep_uuid_interval_and_integer_fences() {
    let Some(mut f) = Fixture::start() else {
        return;
    };
    let emitted = f.store.emit(&event("delivery", true)).unwrap();
    let (record, first) = f
        .store
        .claim_next(&["observer".into()], "fixture-worker", Some(30))
        .unwrap()
        .unwrap();
    assert_eq!(record.event_id, emitted["event_id"]);
    assert_eq!(first.attempt_count, 1);
    let token = first.lease_token.as_deref().unwrap();
    let foreign = Uuid::new_v4().to_string();
    assert!(!f
        .store
        .renew_lease(&first.delivery_row_id, &foreign, Some(30))
        .unwrap());
    assert!(f
        .store
        .renew_lease(&first.delivery_row_id, token, Some(30))
        .unwrap());
    assert_eq!(
        f.store
            .fail_delivery(
                &first.delivery_row_id,
                token,
                "fixture retry",
                true,
                Some(1),
                Some(10)
            )
            .unwrap(),
        Some("failed".into())
    );
    f.admin("UPDATE forge_agent.jenkins_event_deliveries SET next_attempt_at=clock_timestamp()-interval '1 second'");
    let (_, next) = f
        .store
        .claim_next(&["observer".into()], "fixture-worker", Some(30))
        .unwrap()
        .unwrap();
    assert_eq!(next.attempt_count, 2);
    assert_ne!(next.lease_token, first.lease_token);
    assert!(!f
        .store
        .complete_delivery(&first.delivery_row_id, token, &"b".repeat(64))
        .unwrap());
    assert!(f
        .store
        .complete_delivery(
            &next.delivery_row_id,
            next.lease_token.as_deref().unwrap(),
            &"b".repeat(64)
        )
        .unwrap());
    let deliveries = f
        .store
        .list_deliveries("homelab", None, Some("consumed"), 0, None, 10)
        .unwrap();
    assert_eq!(deliveries["deliveries"].as_array().unwrap().len(), 1);
    let next_event = f.store.emit(&event("dead-letter", true)).unwrap();
    let (_, last) = f
        .store
        .claim_next(&["observer".into()], "fixture-worker", None)
        .unwrap()
        .unwrap();
    assert_eq!(last.event_id, next_event["event_id"]);
    assert_eq!(
        f.store
            .fail_delivery(
                &last.delivery_row_id,
                last.lease_token.as_deref().unwrap(),
                "fixture permanent",
                false,
                None,
                None
            )
            .unwrap(),
        Some("dead_lettered".into())
    );
    assert!(f
        .store
        .claim_next(&["observer".into()], "fixture-worker", None)
        .unwrap()
        .is_none());
}

#[test]
fn legacy_optional_fields_integer_bounds_and_invalid_inputs_are_preserved() {
    let Some(mut f) = Fixture::start() else {
        return;
    };
    let mut legacy = event("legacy-stage", true);
    legacy.action_id = None;
    legacy.branch_scope = None;
    legacy.build_number = Some(i64::from(i32::MAX));
    legacy.queue_id = Some(i64::MAX);
    let emitted = f.store.emit(&legacy).unwrap();
    assert_eq!(f.store.emit(&legacy).unwrap()["deduplicated"], true);
    let stored = f
        .store
        .get_event("homelab", emitted["event_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(stored["event"]["build_number"], i32::MAX);
    assert_eq!(stored["event"]["queue_id"], i64::MAX);
    assert_eq!(stored["event"]["action_id"], serde_json::Value::Null);
    for case in 0..6 {
        let mut invalid = legacy.clone();
        invalid.delivery_id = format!("invalid-{case}");
        match case {
            0 => invalid.build_number = Some(i64::MAX),
            1 => invalid.duration_ms = Some(i64::MAX),
            2 => invalid.occurred_at = "invalid timestamp".into(),
            3 => invalid.started_at = Some("invalid timestamp".into()),
            4 => invalid.action_id = Some("invalid uuid".into()),
            _ => invalid.project_alias = "another-project".into(),
        }
        assert!(f.store.emit(&invalid).is_err());
    }
    let remaining = f
        .store
        .list_events("homelab", 0, 10, None, None, None)
        .unwrap();
    assert_eq!(remaining["events"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["events"][0]["event_id"], emitted["event_id"]);
}
