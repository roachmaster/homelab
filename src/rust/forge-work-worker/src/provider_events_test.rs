use super::*;

const SID: &str = "12345678-1234-1234-1234-123456789012";

#[test]
fn grok_end_to_end() {
    let mut events = GrokEvents::new(None);
    events
        .record(&serde_json::json!({"type": "text", "data": "hello "}))
        .unwrap();
    events
        .record(&serde_json::json!({"type": "text", "data": "world"}))
        .unwrap();
    events
        .record(&serde_json::json!({
            "type": "end", "sessionId": SID,
            "requestId": "req-1", "cwd": "/run/forge-coding-workspace",
            "stopReason": "end_turn",
            "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15,
                      "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}
        }))
        .unwrap();
    assert_eq!(events.response, "hello world");
    assert!(events.complete);
    assert_eq!(events.session.as_deref(), Some(SID));
    assert_eq!(events.usage.unwrap()["total_tokens"], 15);
}

#[test]
fn muse_requires_link_before_start() {
    let mut events = MuseEvents::new();
    let started = serde_json::json!({
        "schema_version": 1, "payload_schema_version": 1,
        "stream": {"id": SID, "kind": "session"}, "sequence": 1,
        "payload_type": "run.lifecycle.started",
        "payload": {"kind": "run_started"},
    });
    assert!(events.record(&started).is_err());
}
