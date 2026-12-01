use super::*;
use serde_json::json;

fn queued_params() -> JenkinsEventEmitParams {
    JenkinsEventEmitParams {
        project_alias: "homelab".to_string(),
        jenkins_instance: "main".to_string(),
        job_name: "forge-exact-candidate".to_string(),
        delivery_id: "abc:1".to_string(),
        event_kind: "build_queued".to_string(),
        occurred_at: "2026-11-27T10:00:00+00:00".to_string(),
        summary: "Jenkins verification queued (queue #7)".to_string(),
        queue_id: Some(7),
        commit_sha: Some("a".repeat(40)),
        ..Default::default()
    }
}

#[test]
fn consumption_receipt_validates_identity_digest_and_observation_key() {
    let event = "123e4567-e89b-42d3-a456-426614174001";
    let digest = "a".repeat(64);
    let key = "é".repeat(64);
    let receipt = ConsumptionReceipt::create("observer", event, &digest, Some(&key)).unwrap();
    assert_eq!(receipt.observation_key.as_deref(), Some(key.as_str()));
    let too_long = format!("{key}x");
    for (consumer, id, hash, observation) in [
        ("", event, digest.as_str(), None),
        ("observer", "not-an-event", &digest, None),
        ("observer", event, "short", None),
        ("observer", event, &digest, Some(too_long.as_str())),
        ("observer", event, &digest, Some("stage\nname")),
    ] {
        assert!(ConsumptionReceipt::create(consumer, id, hash, observation).is_err());
    }
}

#[test]
fn persisted_handler_errors_respect_utf8_byte_boundary_and_empty_reason_fallback() {
    let prefix = "a".repeat(MAX_ERROR_BYTES - 1);
    let reason = format!("{prefix}é");
    assert_eq!(sanitize_error_message(&reason), prefix);
    assert_eq!(
        sanitize_error_message_fallback("\r\n\t", "retryable_handler_error"),
        "retryable_handler_error"
    );
}

#[test]
fn queued_event_validates_and_normalizes() {
    let event = JenkinsEventEmit::create(queued_params()).unwrap();
    assert_eq!(event.occurred_at, "2026-11-27T10:00:00Z");
    assert_eq!(event.observation_key(), "queue:7");
    let payload = event.semantic_payload();
    assert_eq!(payload["event_kind"], json!("build_queued"));
    assert!(payload.get("action_id").is_none());
    // Round trip through the payload (the drain path).
    let rebuilt = JenkinsEventEmit::from_payload(&payload).unwrap();
    assert_eq!(rebuilt, event);
}

#[test]
fn kind_field_rules_are_enforced() {
    let mut params = queued_params();
    params.build_number = Some(3);
    assert!(JenkinsEventEmit::create(params).is_err());
    let mut params = queued_params();
    params.event_kind = "build_completed".to_string();
    params.queue_id = None;
    params.build_number = Some(3);
    assert!(JenkinsEventEmit::create(params.clone()).is_err());
    params.build_result = Some("success".to_string());
    assert!(JenkinsEventEmit::create(params).is_ok());
}

#[test]
fn origins_validate_like_the_python() {
    assert_eq!(
        validate_origin("http://127.0.0.1:18084").unwrap(),
        "http://127.0.0.1:18084"
    );
    assert_eq!(
        validate_origin("https://jenkins.example.test").unwrap(),
        "https://jenkins.example.test"
    );
    assert!(validate_origin("https://jenkins.example.test/").is_err());
    assert!(validate_origin("http://example.test").is_err());
    assert!(validate_origin("https://user@example.test").is_err());
}

#[test]
fn timestamps_normalize_offsets_and_fraction() {
    assert_eq!(
        parse_utc_timestamp("2026-11-27T12:00:00.5+02:00").unwrap(),
        "2026-11-27T10:00:00.500000Z"
    );
    assert!(parse_utc_timestamp("2026-11-27T10:00:00").is_err());
}
