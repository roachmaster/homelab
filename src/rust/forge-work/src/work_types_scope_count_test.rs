use super::*;
#[test]
fn counts_reject_negative_overflow_unknown_and_inconsistent_totals() {
    for value in [
        serde_json::json!({"active":-1,"attention":0,"history":0,"all":0}),
        serde_json::json!({"active":u64::MAX,"attention":1,"history":0,"all":0}),
        serde_json::json!({"active":1,"attention":0,"history":0,"all":0}),
        serde_json::json!({"active":0,"attention":0,"history":0,"all":0,"extra":1}),
    ] {
        assert!(ScopeCounts::from_value(&value).is_none());
    }
    let value = serde_json::json!({"active":1,"attention":2,"history":3,"all":6});
    assert_eq!(ScopeCounts::from_value(&value).unwrap().to_value(), value);
}
