use super::*;

#[test]
fn diagnostic_vectors_match_python() {
    let diagnostic = quota_diagnostic(Some("Error: usage_limit_reached. Resets in 2h 30m."))
        .expect("diagnostic");
    assert_eq!(
        diagnostic["error_sha256"],
        json!("82526a96d24276b19717445a96e6b9c1bb98892abb38c742e408e6bbf9aa1f63")
    );
    assert_eq!(diagnostic["retry_after_seconds"], json!(9000));

    let diagnostic =
        quota_diagnostic(Some("RESOURCE_EXHAUSTED: individual quota reached")).expect("d");
    assert_eq!(
        diagnostic["error_sha256"],
        json!("cf5941071d6e328ed20e8323df0e83ad6340b212bc355de3ea7f767e0a03f0e8")
    );
    assert_eq!(diagnostic["retry_after_seconds"], Value::Null);

    assert!(quota_diagnostic(Some("some prose about quotas")).is_none());
    assert_eq!(
        quota_diagnostic(Some("quota_exceeded resets in 45s")).unwrap()["retry_after_seconds"],
        json!(45)
    );
    // Out-of-order units parse as a match but yield no delay.
    let diagnostic = quota_diagnostic(Some("quota_exceeded resets in 30m 1h")).expect("d");
    assert_eq!(diagnostic["retry_after_seconds"], Value::Null);
    assert_eq!(
        quota_diagnostic(Some("third-party quota exhausted, resets in 1h")).unwrap()
            ["retry_after_seconds"],
        json!(3600)
    );
    // Backtracking: a longer duration whose lookahead
    // fails still matches on its valid prefix.
    assert_eq!(
        quota_diagnostic(Some("quota_exceeded resets in 2h 30mx")).unwrap()["retry_after_seconds"],
        json!(7200)
    );
    assert_eq!(
        quota_diagnostic(Some("quota_exceeded resets in 2h 123456s")).unwrap()
            ["retry_after_seconds"],
        json!(7200)
    );
    assert!(quota_diagnostic(None).is_none());
    assert!(quota_diagnostic(Some("")).is_none());
}

#[test]
fn summary_round_trip_and_bounds() {
    let diagnostic = quota_diagnostic(Some("insufficient_quota")).expect("diagnostic");
    let summary = quota_summary(&diagnostic).expect("summary");
    assert_eq!(
        summary,
        "Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=none error=aeb6f801f8121cdd783d2841b96c3610c227d73b066c2c0c1ed45b9230c4ee80]"
    );
    assert_eq!(parse_quota_summary(Some(&summary)), Some(diagnostic));
    let too_big = format!(
        "Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=86401 error={}]",
        "a".repeat(64)
    );
    assert_eq!(parse_quota_summary(Some(&too_big)), None);
    let none_reset = format!(
        "Provider quota exhausted; waiting for allowance. [forge-provider-quota-v1 reset=none error={}]",
        "b".repeat(64)
    );
    assert_eq!(
        parse_quota_summary(Some(&none_reset)).unwrap()["error_sha256"],
        json!("b".repeat(64))
    );
}
