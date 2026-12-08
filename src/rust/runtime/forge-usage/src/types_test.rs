use super::*;
use serde_json::{json, Value};

#[test]
fn counters_and_names() {
    assert!(is_counter_str("0"));
    assert!(is_counter_str("9999999999999999999999999999999999999999"));
    assert!(!is_counter_str("01"));
    assert!(!is_counter_str("10000000000000000000000000000000000000000"));
    assert!(!is_counter_str(""));
    assert!(is_name("codex-primary.v2"));
    assert!(!is_name("has space"));
    assert!(is_uuid36("123e4567-e89b-12d3-a456-426614174000"));
    assert!(!is_uuid36("123E4567-e89b-12d3-a456-426614174000"));
    assert_eq!(counter(&json!(42), true).unwrap(), Some("42".to_string()));
    assert_eq!(
        counter(&json!("42"), false).unwrap(),
        Some("42".to_string())
    );
    assert!(counter(&json!(4.5), true).is_err());
    assert!(counter(&json!(-1), true).is_err());
}

#[test]
fn timestamps_and_days() {
    assert!(is_valid_timestamp("2026-11-27T10:00:00Z"));
    assert!(is_valid_timestamp("2026-11-27T10:00:00.123456+00:00"));
    assert!(!is_valid_timestamp("2026-02-30T10:00:00Z"));
    assert!(!is_valid_timestamp("2026-11-27T24:00:00Z"));
    assert!(!is_valid_timestamp("2026-11-27T10:00:00+01:00"));
    assert!(is_valid_day("2024-02-29"));
    assert!(!is_valid_day("2026-02-29"));
    assert!(!is_valid_day("2026-2-9"));
}

#[test]
fn decimal_addition_beyond_u128() {
    let forty_nines = "9".repeat(40);
    assert_eq!(
        add_decimal(&forty_nines, "1"),
        format!("1{}", "0".repeat(40))
    );
    assert_eq!(
        sum_counters(&[&forty_nines, "0"]).as_deref(),
        Some(forty_nines.as_str())
    );
    assert!(sum_counters(&[&forty_nines, "1"]).is_none());
    assert_eq!(add_decimal("999", "1"), "1000");
    assert_eq!(add_decimal("0", "0"), "0");
}

fn provider_row() -> Value {
    json!({
        "alias": "codex-primary", "label": "Codex", "provider": "codex",
        "model": "gpt-5", "worker_state": "idle", "active_task_id": null,
        "snapshot_state": "fresh", "observed_at": "2026-11-27T10:00:00Z",
        "source": "codex-app-server/account-metadata", "version": "0.1",
        "last_error": null, "refresh_pending": false,
        "allowance": {"state": "available", "reason": null,
                      "ordinary_usage_allowed": true, "buckets": []},
        "jobs": {"scope": "forge_project", "input_tokens": "10",
                 "output_tokens": "5", "cached_input_tokens": null,
                 "total_tokens": "15", "known_attempts": 2,
                 "unknown_attempts": 1, "elapsed_ms": "1200"},
        "account_activity": {"state": "available", "lifetime_tokens": "100",
                             "daily": [{"day": "2026-11-27", "tokens": "100"}]},
    })
}

#[test]
fn provider_usage_round_trip() {
    let row = provider_row();
    let parsed = ProviderUsage::parse(&row).unwrap();
    assert_eq!(parsed.to_dict(), row);
    let mut bad = row.clone();
    bad["snapshot_state"] = json!("fresh");
    bad["observed_at"] = Value::Null;
    assert!(ProviderUsage::parse(&bad).is_err());
    let mut dup = row.clone();
    dup["allowance"]["buckets"] = json!([
        {"key": "a", "label": "A", "used_percent": 10, "window_minutes": 60, "resets_at": null},
        {"key": "a", "label": "A", "used_percent": 10, "window_minutes": 60, "resets_at": null},
    ]);
    assert!(ProviderUsage::parse(&dup).is_err());
}

#[test]
fn normalize_codex_and_grok() {
    let raw = json!({"input_tokens": 100, "output_tokens": 40, "cached_input_tokens": 25});
    let usage = normalize_attempt_usage("codex", Some(&raw), true).unwrap();
    assert_eq!(usage["input_tokens"], json!("100"));
    assert_eq!(usage["total_tokens"], json!("140"));
    assert_eq!(usage["coverage"], json!("complete"));
    let resumed = normalize_attempt_usage("codex", Some(&raw), false).unwrap();
    assert_eq!(resumed["coverage"], json!("unknown"));
    assert_eq!(resumed["session_provenance"], json!("unverified_baseline"));

    let grok_raw = json!({"input_tokens": 10, "cache_read_input_tokens": 5,
                          "cache_creation_input_tokens": 2, "output_tokens": 3,
                          "total_tokens": 20});
    let grok = normalize_attempt_usage("grok", Some(&grok_raw), true).unwrap();
    assert_eq!(grok["input_tokens"], json!("17"));
    assert_eq!(grok["cached_input_tokens"], json!("5"));

    // Agreeing aliases pass; disagreeing aliases report unknown.
    let agy = json!({"input_tokens": 1, "output_tokens": 1, "total_tokens": 2,
                     "cache_read_tokens": 7, "cached_tokens": 7});
    let usage = normalize_attempt_usage("antigravity", Some(&agy), true).unwrap();
    assert_eq!(usage["cached_input_tokens"], json!("7"));
    let agy_bad = json!({"cache_read_tokens": 7, "cached_tokens": 8});
    let usage = normalize_attempt_usage("antigravity", Some(&agy_bad), true).unwrap();
    assert_eq!(usage["cached_input_tokens"], Value::Null);
}

#[test]
fn snapshot_validation() {
    let snapshot = json!({
        "snapshot_state": "unknown", "observed_at": null, "source": "x",
        "version": "1", "last_error": null,
        "allowance": {"state": "unknown", "reason": null,
                      "ordinary_usage_allowed": null, "buckets": []},
        "account_activity": {"state": "unknown", "lifetime_tokens": null, "daily": []},
        "account_identity": "a".repeat(64),
    });
    assert!(validate_snapshot(&snapshot).is_ok());
    let mut bad = snapshot.clone();
    bad["account_identity"] = json!("A".repeat(64));
    assert!(validate_snapshot(&bad).is_err());
}
