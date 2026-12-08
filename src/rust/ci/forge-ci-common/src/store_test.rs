use super::*;
use crate::config::parse_jenkins_config;
use serde_json::json;

fn config() -> JenkinsConfig {
    parse_jenkins_config(&json!({
        "owner": "leonardo",
        "allowed_projects": ["homelab"],
        "allowed_instances": {
            "primary": {"origin": "https://jenkins.example.com"},
            "local": {"origin": "http://127.0.0.1:18084"}
        },
        "allowed_jobs": {"homelab": ["forge-native-candidate"]},
        "consumers": [
            {"name": "observer", "handler": "observation", "event_kinds": ["build_completed"]}
        ]
    }))
    .expect("config")
}

#[test]
fn event_scope_numbers_params_in_python_order() {
    let config = config();
    let mut builder = SqlBuilder::default();
    let scope = event_scope(&config, &mut builder);
    assert!(scope.starts_with("e.owner_id=$1 AND e.project_alias=ANY($2) AND ("));
    // Instances iterate in alias order (BTreeMap): "local" (explicit
    // port: alias + origins + 1 origin x 3 boundaries x 2 params = 8)
    // precedes "primary" (portless https: alias + origins + 2 origins
    // x 3 boundaries x 2 params = 14); jobs close with 2 more.
    assert_eq!(builder.params.len(), 2 + 8 + 14 + 2);
    assert!(scope.contains("e.jenkins_instance=$3"));
    assert!(scope.contains("left(lower(e.build_url),length($5))=$6"));
    assert!(scope.contains("e.jenkins_instance=$11"));
    assert!(scope.contains("e.job_name=ANY($26)"));
}

#[test]
fn delivery_scope_filters_kinds_and_validates_selection() {
    let config = config();
    let mut builder = SqlBuilder::default();
    let scope = delivery_scope(&config, None, &mut builder).expect("scope");
    assert!(scope.contains("d.consumer_name="));
    let kinds = builder.params.last().expect("kinds param");
    assert_eq!(
        kinds,
        &SqlValue::TextList(vec!["build_completed".to_string()])
    );
    let mut builder = SqlBuilder::default();
    let error = delivery_scope(&config, Some(&["nope".to_string()]), &mut builder).unwrap_err();
    assert_eq!(
        error,
        JenkinsStoreError::Value(
            "Consumer selection exceeds the current enabled catalog".to_string()
        )
    );
}

#[test]
fn row_decoders_normalize_timestamps() {
    let row = json!({
        "event_id": "123e4567-e89b-42d3-a456-426614174000",
        "owner_id": "leonardo",
        "project_alias": "homelab",
        "sequence": 7,
        "jenkins_instance": "primary",
        "job_name": "forge-native-candidate",
        "delivery_id": "d-1",
        "event_kind": "build_completed",
        "build_number": 42,
        "queue_id": null,
        "commit_sha": null,
        "branch": "main",
        "build_result": "success",
        "stage_name": null,
        "stage_status": null,
        "duration_ms": 1200,
        "build_url": null,
        "summary": "done",
        "correlation_id": null,
        "occurred_at": "2026-11-27T10:00:00.5+00:00",
        "received_at": "2026-11-27T10:00:01+00:00",
        "payload_sha256": "a".repeat(64),
        "actor": null,
        "backfilled": false,
        "reconciled": false,
        "completion_time_estimated": false,
        "started_at": null,
        "action_id": null,
        "branch_scope": "main"
    });
    let event = row_to_event(&row).expect("event");
    assert_eq!(event.sequence, 7);
    assert_eq!(event.occurred_at, "2026-11-27T10:00:00.500000Z");
    assert_eq!(event.received_at, "2026-11-27T10:00:01Z");
    assert_eq!(event.build_result, Some(JenkinsBuildResult::Success));
}
