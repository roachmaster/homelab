use super::*;

#[test]
fn token_round_trip() {
    let (id, token) = generate_token();
    assert!(is_token_id(&id));
    assert_eq!(parse_token(&token), Some(id));
    assert_eq!(parse_token("hmcp_short"), None);
    assert_eq!(parse_token(&token.to_uppercase()), None);
}

#[test]
fn store_validation() {
    assert!(validate_store(&empty_store()).is_ok());
    let mut bad = empty_store();
    bad["tokens"] = serde_json::json!([{"id": "xyz"}]);
    assert!(validate_store(&bad).is_err());
}

#[test]
fn limiter_locks_out() {
    let limiter = FailureLimiter::new(3, 60, 300, 120);
    assert_eq!(limiter.retry_after("k"), 0);
    for _ in 0..3 {
        limiter.record_failure("k");
    }
    assert!(limiter.retry_after("k") > 0);
    limiter.record_success("other");
    assert_eq!(limiter.retry_after("other"), 0);
}
