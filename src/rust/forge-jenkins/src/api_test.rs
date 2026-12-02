use super::*;
#[test]
fn decode_emit_builds_a_validated_event() {
    let command = decode(
        JenkinsDestination::Emit,
        &json!({
            "project_alias": "homelab", "jenkins_instance": "primary",
            "job_name": "forge-native-candidate", "delivery_id": "d-1",
            "event_kind": "build_completed",
            "occurred_at": "2026-11-27T00:00:00Z", "summary": "done",
            "build_number": 42, "build_result": "success"
        }),
    )
    .expect("decode");
    match command {
        JenkinsCommand::Emit(event) => {
            assert_eq!(event.build_number, Some(42));
            assert_eq!(event.event_kind.value(), "build_completed");
        }
        _ => panic!("expected emit"),
    }
}

#[test]
fn decode_rejects_bool_where_int_is_required() {
    let error = decode(
        JenkinsDestination::List,
        &json!({"project_alias": "homelab", "limit": true}),
    )
    .expect_err("bool limit");
    assert!(matches!(
        error,
        JenkinsStoreError::Rejected { status: 400, .. }
    ));
}

#[test]
fn decode_get_requires_lowercase_uuid36() {
    assert!(decode(
        JenkinsDestination::Get,
        &json!({"project_alias": "homelab", "event_id": "123E4567-E89B-42D3-A456-426614174000"}),
    )
    .is_err());
    assert!(decode(
        JenkinsDestination::Get,
        &json!({"project_alias": "homelab", "event_id": "123e4567-e89b-42d3-a456-426614174000"}),
    )
    .is_ok());
}

#[test]
fn failed_maps_statuses_like_python() {
    let (status, body) = failed(
        Some("req-1"),
        &JenkinsStoreError::Rejected {
            status: 409,
            code: "idempotency_conflict".to_string(),
        },
    );
    assert_eq!(status, 409);
    assert_eq!(body["event"]["kind"], "jenkins_failed");
    assert_eq!(body["event"]["code"], "idempotency_conflict");
    let (status, body) = failed(
        Some("req-1"),
        &JenkinsStoreError::Rejected {
            status: 500,
            code: "boom".to_string(),
        },
    );
    assert_eq!(status, 503);
    assert_eq!(body["event"]["code"], "unavailable");
    let (status, body) = failed(
        None,
        &JenkinsStoreError::Rejected {
            status: 403,
            code: "denied".to_string(),
        },
    );
    assert_eq!(status, 403);
    assert_eq!(body, json!({"error": "invalid_request"}));
}
