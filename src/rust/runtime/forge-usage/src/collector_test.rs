use super::*;
use crate::provider::{system_clock, UsageProviderConfig};
use crate::rpc::ProviderFailure;
use serde_json::json;
use std::os::unix::fs::MetadataExt;
use std::sync::Mutex;

struct StubProvider {
    config: UsageProviderConfig,
    manual: bool,
    snapshot: Value,
}

impl UsageProvider for StubProvider {
    fn config(&self) -> &UsageProviderConfig {
        &self.config
    }

    fn manual_refresh_only(&self) -> bool {
        self.manual
    }

    fn read_snapshot(&self) -> Result<Value, ProviderFailure> {
        Ok(self.snapshot.clone())
    }
}

#[derive(Default)]
struct StubStore {
    refresh: Mutex<Option<Value>>,
    begun: Mutex<Vec<String>>,
    recorded: Mutex<Vec<String>>,
    failed: Mutex<Vec<String>>,
}

impl UsagePollStore for StubStore {
    fn begin_usage_poll(&self, profile_alias: &str) -> Result<Value, String> {
        self.begun.lock().unwrap().push(profile_alias.to_string());
        Ok(json!({"generation": 3, "configuration_epoch": 2}))
    }

    fn next_refresh(&self) -> Result<Option<Value>, String> {
        Ok(self.refresh.lock().unwrap().take())
    }

    fn record_usage(
        &self,
        profile_alias: &str,
        _generation: i64,
        _epoch: i64,
        _snapshot: &Value,
    ) -> Result<bool, String> {
        self.recorded
            .lock()
            .unwrap()
            .push(profile_alias.to_string());
        Ok(true)
    }

    fn fail_usage_poll(
        &self,
        profile_alias: &str,
        _generation: i64,
        _epoch: i64,
        code: &str,
    ) -> Result<(), String> {
        self.failed
            .lock()
            .unwrap()
            .push(format!("{profile_alias}:{code}"));
        Ok(())
    }
}

fn snapshot_value() -> Value {
    json!({
        "snapshot_state": "fresh", "observed_at": "2026-11-27T10:00:00Z",
        "source": "test", "version": "1", "last_error": null,
        "allowance": {"state": "available", "reason": null,
                      "ordinary_usage_allowed": null, "buckets": []},
        "account_activity": {"state": "unknown", "lifetime_tokens": null, "daily": []},
        "account_identity": null,
    })
}

fn provider(alias: &str, manual: bool) -> Box<dyn UsageProvider> {
    Box::new(StubProvider {
        config: UsageProviderConfig::new(alias, "Label", "antigravity", "m", None).unwrap(),
        manual,
        snapshot: snapshot_value(),
    })
}

#[test]
fn round_robin_skips_manual_only() {
    let store = Arc::new(StubStore::default());
    let clock: CollectorClock = Arc::new(|| 100.0);
    let mut collector = UsageCollector::new(
        vec![provider("manual-1", true), provider("auto-1", false)],
        store.clone(),
        60.0,
        300.0,
        clock,
    )
    .unwrap();
    assert!(collector.run_once());
    assert_eq!(store.begun.lock().unwrap().as_slice(), ["auto-1"]);
    assert_eq!(store.recorded.lock().unwrap().as_slice(), ["auto-1"]);
    // Not yet due again.
    assert!(!collector.run_once());
    let _ = system_clock();
}

#[test]
fn refresh_for_unknown_profile_fails_poll() {
    let store = Arc::new(StubStore::default());
    *store.refresh.lock().unwrap() = Some(json!({
        "refresh_id": "123e4567-e89b-12d3-a456-426614174000",
        "profile_alias": "ghost-1", "generation": 1, "configuration_epoch": 1,
    }));
    let clock: CollectorClock = Arc::new(|| 0.0);
    let mut collector = UsageCollector::new(
        vec![provider("auto-1", false)],
        store.clone(),
        60.0,
        300.0,
        clock,
    )
    .unwrap();
    assert!(collector.run_once());
    assert_eq!(
        store.failed.lock().unwrap().as_slice(),
        ["ghost-1:unknown_profile"]
    );
}

#[test]
fn hmac_key_rules() {
    let path = std::env::temp_dir().join(format!("forge-usage-key-test-{}", std::process::id()));
    std::fs::write(&path, "ab".repeat(32)).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let worker_uid = std::fs::metadata(&path).unwrap().uid();
    let key = read_hmac_key(&path, worker_uid).unwrap();
    assert_eq!(key.len(), 32);
    assert_eq!(key[0], 0xab);
    if worker_uid != 0 {
        assert!(read_hmac_key(&path, worker_uid.wrapping_add(1)).is_err());
    }
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    assert!(read_hmac_key(&path, worker_uid).is_err());
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    std::fs::write(&path, vec![7u8; 32]).unwrap();
    assert_eq!(read_hmac_key(&path, worker_uid).unwrap(), vec![7u8; 32]);
    std::fs::write(&path, b"short").unwrap();
    assert!(read_hmac_key(&path, worker_uid).is_err());
    let _ = std::fs::remove_file(&path);
}
