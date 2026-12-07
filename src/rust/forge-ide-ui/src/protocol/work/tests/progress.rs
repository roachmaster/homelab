use super::super::*;
#[test]
fn public_progress_is_optional_bounded_and_has_no_completion_authority() {
    let legacy = r#"{"sequence":1,"kind":"queued","created_at":"2026-11-19T00:00:00Z"}"#;
    assert!(serde_json::from_str::<WorkLogEvent>(legacy).is_err());
    let current = serde_json::json!({"event_id":"77777777-7777-4777-8777-777777777777","correlation_id":"99999999-9999-4999-8999-999999999999","sequence":1,"kind":"queued","created_at":"2026-11-19T00:00:00Z"});
    assert!(serde_json::from_value::<WorkLogEvent>(current)
        .unwrap()
        .progress
        .is_none());
    let mut progress = WorkProgress {
        attempt_id: "11111111-1111-4111-8111-111111111111".into(),
        sequence: 1,
        stage: WorkProgressStage::Plan,
        summary: "1. Inspect\n2. Test".into(),
    };
    assert!(progress.is_valid());
    progress.sequence = 2;
    assert!(!progress.is_valid());
    progress.stage = WorkProgressStage::Progress;
    assert!(progress.is_valid());
    progress.summary = "x".repeat(4097);
    assert!(!progress.is_valid());
    progress.summary = "hidden\u{7f}control".into();
    assert!(!progress.is_valid());
    assert!(serde_json::from_str::<WorkProgress>(r#"{"attempt_id":"11111111-1111-4111-8111-111111111111","sequence":1,"stage":"completed","summary":"done"}"#).is_err());
}
