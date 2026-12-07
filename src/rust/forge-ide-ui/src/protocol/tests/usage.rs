use super::super::*;
#[test]
fn counters_keep_precision_and_percentages_are_finite() {
    assert!(valid_usage_counter(
        "9999999999999999999999999999999999999999"
    ));
    for n in ["", "00", "01", "-1", "1.0", "1e3"] {
        assert!(!valid_usage_counter(n));
    }
    assert!(UsagePercent::try_from(100.0).is_ok());
    assert!(UsagePercent::try_from(f64::NAN).is_err());
    assert!(UsagePercent::try_from(-1.0).is_err());
}
#[test]
fn required_nullable_fields_and_unknown_fields_fail_closed() {
    assert!(serde_json::from_str::<UsageBucket>(
        r#"{"key":"q","label":"Quota","used_percent":null,"window_minutes":null,"resets_at":null}"#
    )
    .is_ok());
    assert!(serde_json::from_str::<UsageBucket>(
        r#"{"key":"q","label":"Quota","window_minutes":null,"resets_at":null}"#
    )
    .is_err());
    assert!(serde_json::from_str::<UsageBucket>(r#"{"key":"q","label":"Quota","used_percent":null,"window_minutes":null,"resets_at":null,"secret":"bad"}"#).is_err());
}
