use super::*;

#[test]
fn strict_records() {
    let value = parse_record(br#"{"type":"thread.started","thread_id":"t-1"}"#, "codex").unwrap();
    assert_eq!(value["thread_id"], "t-1");
    assert_eq!(
        parse_record(br#"{"a":1,"a":2}"#, "codex")
            .unwrap_err()
            .reason,
        "duplicate_field"
    );
    assert_eq!(
        parse_record(br#"[1,2]"#, "codex").unwrap_err().reason,
        "nonobject_record"
    );
    assert_eq!(
        parse_record(b"{\"a\":NaN}", "codex").unwrap_err().reason,
        "nonfinite_number"
    );
    assert_eq!(
        parse_record(&[0xff, 0xfe], "codex").unwrap_err().reason,
        "invalid_utf8"
    );
}

#[test]
fn codex_web_search_alias() {
    let record = br#"{"type":"item.completed","item":{"type":"web_search","id":"item_42","id":"opaque-2","query":"x"}}"#;
    let value = parse_record(record, "codex").unwrap();
    assert_eq!(value["item"]["id"], "item_42");
    // The same shape on another backend stays a duplicate.
    assert_eq!(
        parse_record(record, "grok").unwrap_err().reason,
        "duplicate_field"
    );
}

#[test]
fn diagnostic_validation() {
    let diagnostic = serde_json::json!({
        "version": 1, "backend": "codex", "reason": "duplicate_field",
        "path": "$.item.id", "record_ordinal": 3, "record_byte_count": 42,
        "record_sha256": "0".repeat(64),
    });
    assert!(valid_diagnostic(&diagnostic));
    let mut bad = diagnostic.clone();
    bad["path"] = serde_json::json!("$.secret");
    assert!(!valid_diagnostic(&bad));
}
