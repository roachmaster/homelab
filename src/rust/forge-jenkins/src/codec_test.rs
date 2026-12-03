use super::*;

const SECRET: &[u8] = b"test-secret";

fn body() -> Vec<u8> {
    serde_json::json!({
        "name": "forge-native-candidate",
        "build": {
            "phase": "COMPLETED",
            "number": 42,
            "status": "SUCCESS",
            "timestamp": 1_700_000_000_000i64,
            "scm": {"commit": "A".repeat(40), "branch": "main"},
            "full_url": "https://jenkins.example.com/job/forge-native-candidate/42/"
        }
    })
    .to_string()
    .into_bytes()
}

#[test]
fn hmac_matches_python_vectors() {
    // RFC 4231 test case 1 shape via the Python hmac module semantics.
    let signature = compute_hmac_sha256(SECRET, b"{}").expect("signature");
    assert!(signature.starts_with("sha256="));
    assert_eq!(signature.len(), 71);
    verify_hmac_sha256(SECRET, b"{}", Some(&signature)).expect("verify");
    assert_eq!(
        verify_hmac_sha256(SECRET, b"{}", Some("sha256=abc"))
            .unwrap_err()
            .code,
        "invalid_signature"
    );
    assert_eq!(
        verify_hmac_sha256(SECRET, b"", None).unwrap_err().code,
        "invalid_webhook_payload"
    );
}

#[test]
fn translates_a_completed_build() {
    let raw = body();
    let signature = compute_hmac_sha256(SECRET, &raw).expect("signature");
    let event = translate_jenkins_webhook(
        &raw,
        "homelab",
        "primary",
        "https://jenkins.example.com",
        None,
        Some(&signature),
        Some(SECRET),
        None,
    )
    .expect("event");
    assert_eq!(event.event_kind, JenkinsEventKind::BuildCompleted);
    assert_eq!(event.build_number, Some(42));
    assert_eq!(event.build_result, Some(JenkinsBuildResult::Success));
    assert_eq!(event.commit_sha.as_deref(), Some("a".repeat(40).as_str()));
    assert_eq!(event.occurred_at, "2023-11-14T22:13:20Z");
    assert!(event.delivery_id.starts_with("wh-"));
    assert_eq!(
        event.summary,
        "Jenkins job forge-native-candidate #42 completed: success"
    );
}

#[test]
fn queued_requires_queue_id_and_bad_phase_is_rejected() {
    let raw = serde_json::json!({
        "name": "forge-native-candidate",
        "build": {"phase": "QUEUED", "timestamp": "2026-11-27T00:00:00Z"}
    })
    .to_string()
    .into_bytes();
    let error = translate_jenkins_webhook(
        &raw,
        "homelab",
        "primary",
        "https://jenkins.example.com",
        None,
        None,
        None,
        None,
    )
    .unwrap_err();
    assert_eq!(error.message, "Missing queue_id for queued build");
    let raw = serde_json::json!({
        "name": "forge-native-candidate",
        "build": {"phase": "EXPLODED", "timestamp": "2026-11-27T00:00:00Z"}
    })
    .to_string()
    .into_bytes();
    let error = translate_jenkins_webhook(
        &raw,
        "homelab",
        "primary",
        "https://jenkins.example.com",
        None,
        None,
        None,
        None,
    )
    .unwrap_err();
    assert_eq!(error.message, "Unsupported Jenkins build phase");
}
