use super::*;
use serde_json::json;

#[test]
fn diagnostic_requires_explicit_quota() {
    assert!(quota_diagnostic("HTTP 429 too many requests").is_none());
    assert!(quota_diagnostic("normal model prose about quotas").is_none());
    let found = quota_diagnostic("Error: usage_limit_reached; resets in 1h 30m.")
        .expect("quota diagnostic");
    assert_eq!(found["retry_after_seconds"], json!(5400));
    assert_eq!(found["code"], json!("provider_quota_exhausted"));
    let account =
        quota_diagnostic("Your individual quota reached for today").expect("account quota");
    assert_eq!(account["retry_after_seconds"], Value::Null);
}

#[test]
fn reset_parsing_rules() {
    // Out-of-order units are rejected by the Python validator too.
    let found = quota_diagnostic("quota_exhausted resets in 30m 1h.").unwrap();
    assert_eq!(found["retry_after_seconds"], Value::Null);
    // Over the 24h cap: no delay.
    let found = quota_diagnostic("quota_exhausted resets in 25h.").unwrap();
    assert_eq!(found["retry_after_seconds"], Value::Null);
    let found = quota_diagnostic("insufficient_quota resets in 45s]").unwrap();
    assert_eq!(found["retry_after_seconds"], json!(45));
}

#[test]
fn summary_round_trip() {
    let diagnostic = quota_diagnostic("usage_limit_reached resets in 2h.").unwrap();
    let summary = quota_summary(&diagnostic).unwrap();
    assert!(summary.starts_with("Provider quota exhausted; waiting for allowance."));
    assert_eq!(parse_quota_summary(&summary), Some(diagnostic));
    assert!(parse_quota_summary("Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=99999 error=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa]").is_none());
    assert!(
        quota_summary(&json!({"version": 2, "code": "provider_quota_exhausted",
                                   "error_sha256": "a".repeat(64), "retry_after_seconds": null}))
        .is_err()
    );
}
