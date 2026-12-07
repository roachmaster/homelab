use super::super::FailureLimiter;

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
