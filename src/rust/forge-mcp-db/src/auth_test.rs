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
fn salted_rotation_keeps_the_identity_and_expires_the_previous_secret() {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    let (id, previous) = generate_token();
    let current = generate_token_for_id(&id);
    let salt = token_hex(16);
    let mut store = empty_store();
    store["tokens"] = serde_json::json!([{
        "id": id, "name": "fixture agent", "scopes": ["read"],
        "created_at": crate::util::iso_from_epoch(100),
        "expires_at": crate::util::iso_from_epoch(300),
        "revoked_at": null,
        "rotated_at": crate::util::iso_from_epoch(150),
        "rotation_id": token_hex(16),
        "salt": salt,
        "sha256": salted_token_hash(&salt, &current),
        "previous": {"sha256": token_hash(&previous), "expires_at": crate::util::iso_from_epoch(200)},
    }]);
    assert!(validate_store(&store).is_ok());
    let path = std::env::temp_dir().join(format!("forge-mcp-test-{}.json", token_hex(12)));
    let write_store = |store: &Value| {
        let temporary = path.with_extension("pending");
        std::fs::write(&temporary, store.to_string()).unwrap();
        std::fs::rename(temporary, &path).unwrap();
    };
    write_store(&store);
    let time = Arc::new(AtomicI64::new(199));
    let clock = Arc::clone(&time);
    let auth = BearerTokenAuth::with_clock(
        path.clone(),
        false,
        Box::new(move || clock.load(Ordering::Relaxed)),
    );
    let authenticate =
        |secret| auth.authenticate(&[("Authorization".into(), format!("Bearer {secret}"))]);
    let first = authenticate(&previous).unwrap();
    let replacement = authenticate(&current).unwrap();
    assert_eq!(first, replacement);
    assert_eq!(
        replacement.subject.as_deref(),
        Some(format!("static:{id}").as_str())
    );

    time.store(200, Ordering::Relaxed);
    assert!(authenticate(&previous).is_none());
    assert!(authenticate(&current).is_some());

    store["tokens"][0]["revoked_at"] = serde_json::json!(crate::util::iso_from_epoch(200));
    write_store(&store);
    assert!(authenticate(&current).is_none());
    store["tokens"][0]["salt"] = serde_json::json!("bad");
    assert!(validate_store(&store).is_err());
    std::fs::remove_file(path).unwrap();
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
