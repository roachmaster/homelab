use crate::config::PgConfig;
use crate::jenkins_store_adapter::PgJenkinsStore;
use forge_jenkins::config::{parse_jenkins_config, JenkinsConfig};
use forge_jenkins::events::{JenkinsEventEmit, JenkinsEventEmitParams};
use forge_jenkins::store::{JenkinsStoreError, JenkinsStorePort};
use serde_json::json;

const PROJECT: &str = "homelab";
const INSTANCE: &str = "fixture-ci";
const JOB: &str = "forge-native-candidate";

fn config() -> JenkinsConfig {
    parse_jenkins_config(&json!({
        "owner":"fixture-owner",
        "allowed_projects":[PROJECT],
        "allowed_instances":{
            INSTANCE: {"origin":"https://jenkins.invalid","hmac_secret_env":"FIXTURE_SECRET"}
        },
        "allowed_jobs":{PROJECT:[JOB]},
        "consumers":[{"name":"observer","handler":"observation","event_kinds":["build_completed"]}]
    }))
    .unwrap()
}

fn event() -> JenkinsEventEmit {
    JenkinsEventEmit::create(JenkinsEventEmitParams {
        project_alias: PROJECT.into(),
        jenkins_instance: INSTANCE.into(),
        job_name: JOB.into(),
        delivery_id: "fixture-completed-31".into(),
        event_kind: "build_completed".into(),
        occurred_at: "2026-12-03T00:10:00Z".into(),
        summary: "Fixture verification passed".into(),
        build_number: Some(31),
        queue_id: Some(17),
        build_result: Some("success".into()),
        commit_sha: Some("a".repeat(40)),
        branch: Some("feature/codex".into()),
        build_url: Some("https://jenkins.invalid/job/forge-native-candidate/31/".into()),
        ..Default::default()
    })
    .unwrap()
}

fn without_database() -> PgJenkinsStore {
    // An unavailable connection cannot masquerade as a validation rejection.
    let mut pg = PgConfig::new("fixture-owner");
    pg.host.clear();
    PgJenkinsStore::new(config(), pg)
}

#[test]
fn event_admission_checks_subscription_source_and_typed_fields_before_sql() {
    let mut store = without_database();
    let original = event();
    let denied = JenkinsStoreError::rejected(403, "denied");
    for event in [
        JenkinsEventEmit {
            project_alias: "other".into(),
            ..original.clone()
        },
        JenkinsEventEmit {
            jenkins_instance: "other".into(),
            ..original.clone()
        },
        JenkinsEventEmit {
            job_name: "other".into(),
            ..original.clone()
        },
    ] {
        assert_eq!(store.emit(&event), Err(denied.clone()));
    }
    assert_eq!(
        store.emit(&JenkinsEventEmit {
            build_url: Some("https://another.invalid/job/native/31/".into()),
            ..original.clone()
        }),
        Err(JenkinsStoreError::rejected(400, "invalid_request"))
    );
    for (event, error) in [
        (
            JenkinsEventEmit {
                build_number: Some(i64::MAX),
                ..original.clone()
            },
            "Invalid build_number",
        ),
        (
            JenkinsEventEmit {
                duration_ms: Some(i64::MAX),
                ..original.clone()
            },
            "Invalid duration_ms",
        ),
        (
            JenkinsEventEmit {
                occurred_at: "bad date".into(),
                ..original.clone()
            },
            "Invalid Jenkins timestamp",
        ),
        (
            JenkinsEventEmit {
                started_at: Some("bad date".into()),
                ..original.clone()
            },
            "Invalid Jenkins timestamp",
        ),
        (
            JenkinsEventEmit {
                action_id: Some("bad action".into()),
                ..original
            },
            "Invalid action_id",
        ),
    ] {
        assert_eq!(
            store.emit(&event),
            Err(JenkinsStoreError::Value(error.into()))
        );
    }
}

#[test]
fn scoped_reads_and_claims_reject_invalid_parameters_without_connecting() {
    let mut store = without_database();
    let denied = JenkinsStoreError::rejected(403, "denied");
    assert_eq!(
        store.list_events("other", 0, 10, None, None, None),
        Err(denied.clone())
    );
    assert_eq!(store.get_event("other", "irrelevant"), Err(denied.clone()));
    assert_eq!(
        store.get_observation(PROJECT, "unknown", JOB, "irrelevant"),
        Err(denied)
    );
    for result in [
        store.list_events(PROJECT, -1, 10, None, None, None),
        store.list_events(PROJECT, 0, 0, None, None, None),
        store.list_events(PROJECT, 0, 10, Some("../invalid"), None, None),
        store.list_events(PROJECT, 0, 10, None, None, Some("abbreviated")),
        store.get_event(PROJECT, "invalid-event"),
        store.list_deliveries(PROJECT, None, None, 0, Some("observer"), 10),
        store.list_deliveries(PROJECT, Some("bad name"), None, 0, None, 10),
    ] {
        assert!(
            matches!(result, Err(JenkinsStoreError::Value(_))),
            "{result:?}"
        );
    }
    assert_eq!(
        store.list_deliveries(PROJECT, None, Some("unknown"), 0, None, 10),
        Err(JenkinsStoreError::rejected(400, "invalid_request"))
    );
    assert!(store.claim_next(&[], "fixture", None).unwrap().is_none());
    assert!(matches!(
        store.claim_next(&["observer".into()], "fixture", Some(1)),
        Err(JenkinsStoreError::Value(_))
    ));
    assert_eq!(
        store.renew_lease("bad-row", "bad-token", None),
        Err(JenkinsStoreError::Value("Invalid delivery_row_id".into()))
    );
    let valid_row = "11111111-1111-4111-8111-111111111111";
    assert_eq!(
        store.complete_delivery(valid_row, "bad-token", &"a".repeat(64)),
        Err(JenkinsStoreError::Value("Invalid lease_token".into()))
    );
    assert_eq!(
        store.fail_delivery(valid_row, "bad-token", "fixture", true, None, None),
        Err(JenkinsStoreError::Value("Invalid lease_token".into()))
    );
}
