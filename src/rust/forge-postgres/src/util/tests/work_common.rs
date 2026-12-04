//! Shared work formatting, serialization, and validation behavior.

use super::*;

#[test]
fn intent_digest_matches_python_canonical_form() {
    // Python: sha256_canonical({"b": 1, "a": {"d": [true, None], "c": "x"}})
    // canonical bytes: {"a":{"c":"x","d":[true,null]},"b":1}
    let value = serde_json::json!({"b": 1, "a": {"d": [true, null], "c": "x"}});
    let mut hasher = Sha256::new();
    hasher.update(br#"{"a":{"c":"x","d":[true,null]},"b":1}"#);
    let expected = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert_eq!(intent_digest(&value), expected);
}

#[test]
fn prepare_title_takes_first_line_collapsed() {
    assert_eq!(
        prepare_title("  \n  Fix   the\tthing  \nsecond line").expect("title"),
        "Fix the thing"
    );
    assert!(prepare_title("  \n\n").is_err());
}

#[test]
fn format_ts_seconds_and_micros() {
    let plain = DateTime::parse_from_rfc3339("2026-11-26T12:00:00Z")
        .expect("ts")
        .with_timezone(&Utc);
    assert_eq!(format_ts(plain), "2026-11-26T12:00:00Z");
    let micros = DateTime::parse_from_rfc3339("2026-11-26T12:00:00.123456Z")
        .expect("ts")
        .with_timezone(&Utc);
    assert_eq!(format_ts(micros), "2026-11-26T12:00:00.123456Z");
}
