use super::*;
use crate::provider::iso_from_epoch;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

#[test]
fn rfc3339_rules() {
    assert!(is_valid_utc_rfc3339("2026-11-27T10:00:00Z"));
    assert!(is_valid_utc_rfc3339("2026-11-27T10:00:00.123456Z"));
    assert!(!is_valid_utc_rfc3339("2026-11-27T10:00:00.1234567Z"));
    assert!(!is_valid_utc_rfc3339("2026-11-27T10:00:00+00:00"));
}

#[test]
fn attempt_usage_validation() {
    let usage = json!({
        "input_tokens": "10", "output_tokens": null,
        "cached_input_tokens": null, "total_tokens": "10",
        "source": "codex-exec-turn-v1", "coverage": "partial",
        "session_provenance": "fresh_session",
    });
    assert!(validate_attempt_usage(&usage).is_ok());
    let mut bad = usage.clone();
    bad["source"] = json!("other");
    assert!(validate_attempt_usage(&bad).is_err());
}

#[test]
fn snapshot_sanitizer_rebuilds() {
    let snapshot = json!({
        "snapshot_state": "fresh", "observed_at": "2026-11-27T10:00:00Z",
        "source": "s", "version": "1", "last_error": null,
        "allowance": {"state": "available", "reason": null,
                      "ordinary_usage_allowed": true,
                      "buckets": [{"key": "codex.primary", "label": "Codex",
                                   "used_percent": 25, "window_minutes": 300,
                                   "resets_at": null}]},
        "account_activity": {"state": "available", "lifetime_tokens": "5",
                             "daily": [{"day": "2026-11-27", "tokens": "5"}]},
        "account_identity": null,
    });
    let sanitized = validate_provider_snapshot(&snapshot).unwrap();
    assert_eq!(
        sanitized["allowance"]["buckets"][0]["key"],
        json!("codex.primary")
    );
    let mut bad = snapshot.clone();
    bad["account_activity"]["daily"][0]["tokens"] = json!("05");
    assert!(validate_provider_snapshot(&bad).is_err());
}

struct EmptyPort;

impl UsageStorePort for EmptyPort {
    fn overview_data(
        &self,
        _owner: &str,
        _profiles: &[String],
        _project: &str,
    ) -> StoreResult<OverviewData> {
        Ok(OverviewData {
            db_now: 1_764_000_000.0,
            ..Default::default()
        })
    }

    fn enqueue_refresh(
        &self,
        _owner: &str,
        _profiles: &[String],
        _project: &str,
        _coalesce: i64,
    ) -> StoreResult<RefreshOutcome> {
        Ok(RefreshOutcome::Queued {
            refresh_id: "123e4567-e89b-12d3-a456-426614174000".to_string(),
        })
    }
}

fn test_config() -> UsageConfig {
    let mut profiles = BTreeMap::new();
    profiles.insert(
        "codex-primary".to_string(),
        UsageProfileInfo {
            label: "Codex".to_string(),
            backend: "codex".to_string(),
            model: "gpt-5".to_string(),
        },
    );
    UsageConfig {
        owner: "homelab".to_string(),
        allowed_projects: vec!["homelab".to_string()],
        profiles,
    }
}

#[test]
fn overview_defaults_and_refresh() {
    let store = UsageStore::new(
        test_config(),
        Arc::new(EmptyPort),
        USAGE_SNAPSHOT_STALE_SECONDS,
        USAGE_REFRESH_COALESCE_SECONDS,
    )
    .unwrap();
    let overview = store.overview("homelab", None).unwrap();
    let row = &overview["providers"][0];
    assert_eq!(row["worker_state"], json!("unknown"));
    assert_eq!(row["snapshot_state"], json!("unknown"));
    assert_eq!(row["source"], json!("unobserved"));
    assert_eq!(row["jobs"]["known_attempts"], json!(0));
    assert!(store.overview("other-project", None).is_err());
    let refresh = store.request_refresh("homelab", None).unwrap();
    assert_eq!(refresh["coalesced"], json!(false));
    assert_eq!(refresh["profiles"], json!(["codex-primary"]));
}

#[test]
fn timestamp_formatting() {
    assert_eq!(
        format_timestamp(1_764_000_000.0),
        iso_from_epoch(1_764_000_000)
    );
    assert!(format_timestamp(1_764_000_000.5).ends_with(".500000Z"));
}
