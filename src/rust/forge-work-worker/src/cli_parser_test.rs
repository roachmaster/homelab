use super::*;

fn proof() -> StopProof {
    StopProof {
        unit_name: "forge-coding-x".to_string(),
        scope_stopped: true,
        source: "test".to_string(),
        checked_at: "2026-11-27T00:00:00Z".to_string(),
    }
}

#[test]
fn codex_happy_path() {
    let mut parser = CliParser::new("codex", None).unwrap();
    let id = "12345678-1234-1234-1234-123456789012";
    parser
        .feed(
            format!("{{\"type\":\"thread.started\",\"thread_id\":\"{id}\"}}\n").as_bytes(),
            false,
        )
        .unwrap();
    parser
        .feed(
            b"{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"done\"}}\n",
            false,
        )
        .unwrap();
    parser
        .feed(
            b"{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":3}}\n",
            false,
        )
        .unwrap();
    let outcome = parser.finish(0, proof(), false).unwrap();
    assert_eq!(outcome.status, "awaiting_review");
    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.conversation_id.as_deref(), Some(id));
}

#[test]
fn codex_quota_failure() {
    let mut parser = CliParser::new("codex", None).unwrap();
    parser
        .feed(
            b"{\"type\":\"error\",\"message\":\"usage_limit_reached; resets in 10m\"}\n",
            false,
        )
        .unwrap();
    let outcome = parser.finish(1, proof(), false).unwrap();
    assert_eq!(outcome.status, "quota_blocked");
    assert!(outcome.quota_diagnostic.is_some());
}

#[test]
fn malformed_record_carries_diagnostic() {
    let mut parser = CliParser::new("codex", None).unwrap();
    let error = parser.feed(b"{\"a\":1,\"a\":2}\n", false).unwrap_err();
    match error {
        WorkerError::Transport { diagnostic } => {
            assert!(diagnostic.contains("duplicate_field"));
        }
        other => panic!("unexpected error: {other}"),
    }
}
