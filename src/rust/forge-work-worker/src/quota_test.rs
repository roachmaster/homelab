use super::*;

#[test]
fn classifies_quota_and_reset() {
    let diagnostic = quota_diagnostic("Error: usage_limit_reached. Resets in 2h 30m.").unwrap();
    assert_eq!(diagnostic["retry_after_seconds"], 9000);
    assert_eq!(diagnostic["code"], "provider_quota_exhausted");
    assert!(quota_diagnostic("HTTP 429 too many requests").is_none());
    let account = quota_diagnostic("Your individual quota reached").unwrap();
    assert_eq!(account["retry_after_seconds"], serde_json::Value::Null);
    // Out-of-order units are not a valid reset.
    let bad = quota_diagnostic("quota_exhausted; resets in 30m 2h").unwrap();
    assert_eq!(bad["retry_after_seconds"], serde_json::Value::Null);
}

#[test]
fn summary_round_trips() {
    let diagnostic = quota_diagnostic("insufficient_quota, resets in 45s").unwrap();
    let summary = quota_summary(&diagnostic).unwrap();
    assert!(summary.contains("reset=45"));
    assert_eq!(parse_quota_summary(&summary), Some(diagnostic));
    assert!(parse_quota_summary("Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=99999 error=0000000000000000000000000000000000000000000000000000000000000000]").is_none());
}
