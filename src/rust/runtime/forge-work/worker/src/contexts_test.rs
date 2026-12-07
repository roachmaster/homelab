use super::*;

#[test]
fn build_context_validation() {
    let log = b"build output".to_vec();
    let metadata = serde_json::json!({
        "feedback_id": "f-1", "feedback_sha256": "abc",
        "sanitized_log_sha256": sha256_hex(&log),
    });
    let build = BuildContext {
        metadata: serde_json::to_vec(&metadata).unwrap(),
        log,
        feedback_id: "f-1".to_string(),
        feedback_sha256: "abc".to_string(),
    };
    assert!(build.validate(Some("f-1"), Some("abc")).is_ok());
    assert!(build.validate(Some("other"), Some("abc")).is_err());
}
