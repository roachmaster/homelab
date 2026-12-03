use super::*;
use serde_json::json;

fn fixed_clock() -> UsageClock {
    Arc::new(|| "2026-11-27T10:00:00Z".to_string())
}

fn config(provider: &str) -> UsageProviderConfig {
    let process = if matches!(provider, "codex" | "muse") {
        Some(
            MetadataProcessConfig::new(
                std::path::PathBuf::from("/opt/bin/tool"),
                std::path::PathBuf::from("/home/worker"),
                None,
                None,
                None,
                15.0,
            )
            .unwrap(),
        )
    } else {
        None
    };
    UsageProviderConfig::new("alias-1", "Label", provider, "model-1", process).unwrap()
}

#[test]
fn static_providers() {
    let agy = AntigravityUsageProvider {
        config: config("antigravity"),
        clock: fixed_clock(),
    };
    let snap = agy.read_snapshot().unwrap();
    assert_eq!(snap["allowance"]["reason"], json!("unsupported_headless"));
    let grok = GrokUsageProvider {
        config: config("grok"),
        clock: fixed_clock(),
        version: "9.9".to_string(),
    };
    assert!(grok.manual_refresh_only());
    assert_eq!(grok.read_snapshot().unwrap()["version"], json!("9.9"));
}

#[test]
fn quota_windows_mapping() {
    let raw = json!({
        "ordinaryUsageAllowed": true,
        "rateLimits": {"limitId": "codex", "limitName": "Codex",
                       "primary": {"usedPercent": 25, "windowDurationMins": 300, "resetsAt": 1764338400},
                       "secondary": null},
    });
    let allowance = quota_windows(&raw).unwrap();
    assert_eq!(allowance["state"], json!("available"));
    assert_eq!(allowance["buckets"][0]["key"], json!("codex.primary"));
    assert_eq!(allowance["buckets"][0]["label"], json!("Codex · Primary"));
    assert_eq!(
        allowance["buckets"][0]["resets_at"],
        json!(iso_from_epoch(1764338400))
    );
    let empty = quota_windows(&json!({"rateLimits": {}})).unwrap();
    assert_eq!(empty["state"], json!("unknown"));
    assert_eq!(empty["reason"], json!("no_windows"));
}

#[test]
fn activity_normalizer() {
    let raw = json!({
        "summary": {"lifetimeTokens": 12345},
        "dailyUsageBuckets": [
            {"startDate": "2026-11-27", "tokens": 100},
            {"startDate": "2026-11-26", "tokens": "50"},
        ],
    });
    let activity = activity_value(Some(&raw)).unwrap();
    assert_eq!(activity["lifetime_tokens"], json!("12345"));
    assert_eq!(activity["daily"][0]["day"], json!("2026-11-26"));
    let unavailable = activity_value(None).unwrap();
    assert_eq!(unavailable["state"], json!("unavailable"));
}

#[test]
fn muse_provider_schema_gate() {
    struct Reader(Value);
    impl MuseReader for Reader {
        fn read(&self) -> ProviderResult<Value> {
            Ok(self.0.clone())
        }
    }
    let provider = MuseUsageProvider {
        config: config("muse"),
        process: Box::new(Reader(json!({
            "schemaVersion": 1, "allowance": null,
            "reason": "no_allowance", "hint": null,
        }))),
        clock: fixed_clock(),
        version: "1.0".to_string(),
    };
    let snap = provider.read_snapshot().unwrap();
    assert_eq!(snap["last_error"], json!("setup_required"));
    let bad = MuseUsageProvider {
        config: config("muse"),
        process: Box::new(Reader(json!({"schemaVersion": 2}))),
        clock: fixed_clock(),
        version: "1.0".to_string(),
    };
    assert_eq!(bad.read_snapshot().unwrap_err().code, "malformed_metadata");
}

#[test]
fn hmac_matches_python() {
    // HMAC-SHA256(key="key", msg="The quick brown fox jumps over the
    // lazy dog") is a published test vector.
    assert_eq!(
        hmac_sha256_hex(b"key", b"The quick brown fox jumps over the lazy dog"),
        "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
    );
}
