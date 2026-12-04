//! Decodes scoped worker delivery context and rejects malformed evidence.

use super::*;
use serde_json::json;

#[test]
fn native_delivery_context_decodes() {
    let ctx = NativeDeliveryContext::from_json(json!({
        "feedback_id": "11111111-1111-1111-1111-111111111111",
        "feedback_sha256": "ab12",
        "review_id": "22222222-2222-2222-2222-222222222222",
        "source_task_id": "33333333-3333-3333-3333-333333333333",
        "source_attempt_id": "44444444-4444-4444-4444-444444444444",
        "candidate_commit": "0123456789abcdef0123456789abcdef01234567",
        "gate_manifest_sha256": "cd34",
        "delivery_failure": {"reason": "gate"}
    }))
    .unwrap();
    assert_eq!(ctx.candidate_commit.len(), 40);
    assert_eq!(ctx.delivery_failure["reason"], "gate");
}

#[test]
fn native_delivery_context_missing_key_is_protocol() {
    let mut bad = json!({
        "feedback_id": "11111111-1111-1111-1111-111111111111",
        "feedback_sha256": "ab12",
        "review_id": "22222222-2222-2222-2222-222222222222",
        "source_task_id": "33333333-3333-3333-3333-333333333333",
        "source_attempt_id": "44444444-4444-4444-4444-444444444444",
        "candidate_commit": "0123456789abcdef0123456789abcdef01234567",
        "gate_manifest_sha256": "cd34"
    });
    assert!(matches!(
        NativeDeliveryContext::from_json(bad.clone()),
        Err(AdapterError::Protocol(_))
    ));
    bad["delivery_failure"] = json!({});
    assert!(NativeDeliveryContext::from_json(bad).is_ok());
}
