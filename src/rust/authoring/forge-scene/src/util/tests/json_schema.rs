use super::super::json_schema::{matches_pattern, validate};
use serde_json::json;

#[test]
fn identifier_patterns_are_checked() {
    assert!(matches_pattern("^[a-z][a-z0-9_]*$", "bare_neck").unwrap());
    assert!(!matches_pattern("^[a-z][a-z0-9_]*$", "BareNeck").unwrap());
    assert!(matches_pattern("^[A-Z][A-Za-z0-9]*$", "OwnerTag").unwrap());
    assert!(matches_pattern("^[a-z][a-z0-9_]*\\.[a-z][a-z0-9_]*$", "collar.read").unwrap());
    assert!(!matches_pattern("^[a-z][a-z0-9_]*\\.[a-z][a-z0-9_]*$", "collar").unwrap());
}

#[test]
fn unknown_fields_and_keywords_are_rejected() {
    let schema = json!({"type": "object", "additionalProperties": false, "properties": {"a": {"type": "string"}}});
    assert!(validate(&schema, &json!({"a": "x"})).is_ok());
    assert!(validate(&schema, &json!({"b": "x"})).is_err());
    assert!(validate(&json!({"oneOf": []}), &json!(1)).is_err());
}
