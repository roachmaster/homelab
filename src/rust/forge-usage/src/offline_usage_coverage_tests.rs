//! Offline coverage for `forge-usage` `store`, `provider`, and `collector`.

use crate::collector::{UsageCollector, UsagePollStore};
use crate::provider::{
    iso_from_epoch, system_clock, AdapterVersions, UsageProvider, UsageProviderConfig,
    UsageProviderFactory,
};
use crate::rpc::{
    GroupSignal, HostSystem, MetadataProcess, MetadataProcessConfig, MetadataProcessFactory,
    ProcessPorts, ProviderFailure, ProviderResult, SpawnSpec, StreamEvent, StreamKind,
};
use crate::store::{
    format_timestamp, is_valid_utc_rfc3339, validate_attempt_usage, validate_provider_snapshot,
    ActiveRow, AttemptRow, OverviewData, ReadinessRow, RefreshOutcome, RejectedError, SnapshotRow,
    StoreResult, UsageConfig, UsageProfileInfo, UsageReadStore, UsageStore, UsageStoreError,
    UsageStorePort,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct NoopProc;
impl MetadataProcess for NoopProc {
    fn pid(&self) -> u32 {
        1
    }
    fn write_stdin(&mut self, _bytes: &[u8]) -> ProviderResult<()> {
        Ok(())
    }
    fn close_stdin(&mut self) {}
    fn next_event(&mut self, _timeout: Duration) -> Option<(StreamKind, StreamEvent)> {
        None
    }
    fn wait(&mut self, _timeout: Duration) -> ProviderResult<i32> {
        Ok(0)
    }
    fn close_streams(&mut self) {}
}
struct NoopFactory;
impl MetadataProcessFactory for NoopFactory {
    fn spawn(&self, _spec: &SpawnSpec) -> ProviderResult<Box<dyn MetadataProcess>> {
        Ok(Box::new(NoopProc))
    }
}
struct NoopSys;
impl HostSystem for NoopSys {
    fn signal_group(&self, _pid: u32, _signal: GroupSignal) -> ProviderResult<()> {
        Ok(())
    }
    fn group_alive(&self, _pid: u32) -> bool {
        false
    }
    fn chown(&self, _path: &Path, _uid: u32, _gid: u32) -> ProviderResult<()> {
        Ok(())
    }
}

fn stub_ports() -> Arc<ProcessPorts> {
    Arc::new(ProcessPorts {
        factory: Arc::new(NoopFactory),
        system: Arc::new(NoopSys),
        sleep: Arc::new(|_| {}),
        euid: 1000,
        egid: 1000,
        own_pid: 1,
        own_pgid: 1,
    })
}

struct FakeStorePort {
    coalesced: bool,
}

impl UsageStorePort for FakeStorePort {
    fn overview_data(
        &self,
        _owner: &str,
        _profiles: &[String],
        _project_alias: &str,
    ) -> StoreResult<OverviewData> {
        Ok(OverviewData {
            db_now: 1_765_000_000.0,
            snapshots: vec![SnapshotRow {
                profile_alias: "agy-primary".into(),
                snapshot_state: "fresh".into(),
                observed_at: Some(1_765_000_000.0),
                source: "agy-headless/allowance-capability".into(),
                version: "1.0".into(),
                last_error: None,
                allowance: json!({"state": "unknown", "reason": null, "ordinary_usage_allowed": true, "buckets": []}),
                account_activity: json!({"state": "unknown", "lifetime_tokens": "42", "daily": [{"day": "2026-12-05", "tokens": "42"}]}),
            }],
            readiness: vec![ReadinessRow {
                profiles: json!([{"alias": "agy-primary", "backend": "antigravity", "model": "gemini-3"}]),
                is_fresh: true,
            }],
            active: vec![ActiveRow {
                project_alias: "homelab".into(),
                task_id: "11111111-1111-4111-8111-111111111111".into(),
                agent_profile: "agy-primary".into(),
            }],
            refresh_pending: vec!["grok-fast".into()],
            attempts: vec![AttemptRow {
                agent_profile: "agy-primary".into(),
                usage_json: Some(json!({
                    "input_tokens": "10",
                    "output_tokens": "5",
                    "cached_input_tokens": "2",
                    "total_tokens": "15",
                    "source": "agy-result-v1",
                    "coverage": "complete",
                    "session_provenance": "fresh_session"
                })),
                started_at: Some(100.0),
                finished_at: Some(101.5),
            }],
        })
    }

    fn enqueue_refresh(
        &self,
        _owner: &str,
        _profiles: &[String],
        _project_alias: &str,
        _coalesce_seconds: i64,
    ) -> StoreResult<RefreshOutcome> {
        let id = "11111111-1111-4111-8111-111111111111".to_string();
        if self.coalesced {
            Ok(RefreshOutcome::Coalesced { refresh_id: id })
        } else {
            Ok(RefreshOutcome::Queued { refresh_id: id })
        }
    }
}

struct FakePollStore {
    recorded: Mutex<Vec<Value>>,
    failed: Mutex<Vec<String>>,
    fail_record: bool,
    refresh_once: Mutex<Option<Value>>,
}

impl UsagePollStore for FakePollStore {
    fn begin_usage_poll(&self, _profile_alias: &str) -> Result<Value, String> {
        Ok(json!({"generation": 1, "configuration_epoch": 2}))
    }
    fn next_refresh(&self) -> Result<Option<Value>, String> {
        Ok(self.refresh_once.lock().unwrap().take())
    }
    fn record_usage(
        &self,
        _profile_alias: &str,
        _generation: i64,
        _configuration_epoch: i64,
        snapshot: &Value,
    ) -> Result<bool, String> {
        if self.fail_record {
            return Err("db_down".into());
        }
        self.recorded.lock().unwrap().push(snapshot.clone());
        Ok(true)
    }
    fn fail_usage_poll(
        &self,
        _profile_alias: &str,
        _generation: i64,
        _configuration_epoch: i64,
        code: &str,
    ) -> Result<(), String> {
        self.failed.lock().unwrap().push(code.to_string());
        Ok(())
    }
}

struct FailingProvider {
    cfg: UsageProviderConfig,
    code: String,
}
impl UsageProvider for FailingProvider {
    fn config(&self) -> &UsageProviderConfig {
        &self.cfg
    }
    fn read_snapshot(&self) -> ProviderResult<Value> {
        Err(ProviderFailure::new(&self.code))
    }
}

#[test]
fn offline_store_provider_and_collector_cover_branches() {
    assert!(is_valid_utc_rfc3339("2026-12-05T12:00:00Z"));
    assert!(is_valid_utc_rfc3339("2026-12-05T12:00:00.123456Z"));
    assert!(!is_valid_utc_rfc3339("2026-12-05T12:00:00"));
    assert!(!format_timestamp(1_765_000_000.25).is_empty());
    let _ = iso_from_epoch(1_765_000_000);
    assert!(!(system_clock())().is_empty());

    let valid_att = json!({
        "input_tokens": "10",
        "output_tokens": "5",
        "cached_input_tokens": null,
        "total_tokens": "15",
        "source": "codex-exec-turn-v1",
        "coverage": "partial",
        "session_provenance": "fresh_session"
    });
    assert!(validate_attempt_usage(&valid_att).is_ok());
    assert!(validate_attempt_usage(&json!({"only": 1})).is_err());

    let valid_snap = json!({
        "snapshot_state": "fresh",
        "observed_at": "2026-12-05T12:00:00Z",
        "source": "agy-headless/allowance-capability",
        "version": "1.0",
        "last_error": null,
        "allowance": {
            "state": "available",
            "reason": null,
            "ordinary_usage_allowed": true,
            "buckets": [{
                "key": "daily",
                "label": "Daily",
                "used_percent": 10.5,
                "window_minutes": 1440,
                "resets_at": "2026-12-06T00:00:00Z"
            }]
        },
        "account_activity": {
            "state": "available",
            "lifetime_tokens": "100",
            "daily": [{"day": "2026-12-05", "tokens": "100"}]
        },
        "account_identity": null
    });
    assert!(validate_provider_snapshot(&valid_snap).is_ok());
    assert!(validate_provider_snapshot(&json!({"snapshot_state": "bad"})).is_err());

    let mut profiles = BTreeMap::new();
    profiles.insert(
        "agy-primary".into(),
        UsageProfileInfo {
            label: "Gemini".into(),
            backend: "antigravity".into(),
            model: "gemini-3".into(),
        },
    );
    profiles.insert(
        "grok-fast".into(),
        UsageProfileInfo {
            label: "Grok".into(),
            backend: "grok".into(),
            model: "grok-3".into(),
        },
    );
    let cfg = UsageConfig {
        owner: "leonardo".into(),
        allowed_projects: vec!["homelab".into()],
        profiles,
    };
    assert!(UsageStore::new(
        cfg.clone(),
        Arc::new(FakeStorePort { coalesced: false }),
        0,
        1
    )
    .is_err());
    assert!(UsageStore::new(
        cfg.clone(),
        Arc::new(FakeStorePort { coalesced: false }),
        10,
        -1
    )
    .is_err());

    let store = UsageStore::new(
        cfg.clone(),
        Arc::new(FakeStorePort { coalesced: false }),
        900,
        15,
    )
    .unwrap();
    assert_eq!(store.owner(), "leonardo");
    assert_eq!(store.config().owner, "leonardo");
    let ov = store.overview("homelab", None).unwrap();
    assert_eq!(ov["providers"].as_array().unwrap().len(), 2);
    assert!(store.overview("unknown", None).is_err());
    assert!(store.overview("homelab", Some(&[])).is_err());
    let ref_q = store
        .request_refresh("homelab", Some("agy-primary"))
        .unwrap();
    assert_eq!(ref_q["coalesced"], json!(false));

    let coal = UsageStore::new(cfg, Arc::new(FakeStorePort { coalesced: true }), 900, 15).unwrap();
    assert_eq!(
        coal.request_refresh("homelab", None).unwrap()["coalesced"],
        json!(true)
    );
    let _ = UsageStoreError::from(RejectedError::new(400, "invalid"));

    // Provider configs + factory
    assert!(UsageProviderConfig::new("a", "L", "bad", "m", None).is_err());
    assert!(UsageProviderConfig::new("a", "L", "codex", "m", None).is_err());
    let muse_bad = MetadataProcessConfig {
        binary: PathBuf::from("/usr/bin/false"),
        home: PathBuf::from("/tmp/h"),
        code_home: Some(PathBuf::from("/tmp/c")),
        run_uid: None,
        run_gid: None,
        timeout_seconds: 5.0,
    };
    assert!(UsageProviderConfig::new("m", "Muse", "muse", "m1", Some(muse_bad)).is_err());

    let agy_cfg =
        UsageProviderConfig::new("agy-primary", "Gemini", "antigravity", "g3", None).unwrap();
    let grok_cfg = UsageProviderConfig::new("grok-fast", "Grok", "grok", "gk3", None).unwrap();
    assert!(UsageProviderFactory::new(
        agy_cfg.clone(),
        vec![0u8; 8],
        stub_ports(),
        None,
        AdapterVersions {
            codex: "1".into(),
            grok: "1".into(),
            muse: "1".into()
        },
        system_clock()
    )
    .is_err());

    let agy_prov = UsageProviderFactory::new(
        agy_cfg.clone(),
        vec![1u8; 32],
        stub_ports(),
        None,
        AdapterVersions {
            codex: "1".into(),
            grok: "1".into(),
            muse: "1".into(),
        },
        system_clock(),
    )
    .unwrap()
    .create()
    .unwrap();
    let grok_prov = UsageProviderFactory::new(
        grok_cfg,
        vec![1u8; 32],
        stub_ports(),
        None,
        AdapterVersions {
            codex: "1".into(),
            grok: "1".into(),
            muse: "1".into(),
        },
        system_clock(),
    )
    .unwrap()
    .create()
    .unwrap();
    assert!(grok_prov.manual_refresh_only());
    assert!(agy_prov.read_snapshot().is_ok());

    // Collector run_once success, retry-after-failure, and fail_usage_poll
    let poll_store = Arc::new(FakePollStore {
        recorded: Mutex::new(Vec::new()),
        failed: Mutex::new(Vec::new()),
        fail_record: false,
        refresh_once: Mutex::new(Some(json!({
            "refresh_id": "11111111-1111-4111-8111-111111111111",
            "profile_alias": "agy-primary",
            "generation": 1,
            "configuration_epoch": 2
        }))),
    });
    let mut now_val = 100.0f64;
    let now_ref = Arc::new(Mutex::new(now_val));
    let clk = {
        let now_ref = Arc::clone(&now_ref);
        Arc::new(move || *now_ref.lock().unwrap())
    };
    let Err(collector) = UsageCollector::new(
        vec![
            agy_prov,
            Box::new(FailingProvider {
                cfg: agy_cfg.clone(),
                code: "timeout".into(),
            }),
        ],
        poll_store.clone(),
        30.0,
        120.0,
        clk.clone(),
    ) else {
        panic!("expected duplicate provider alias failure");
    };
    assert!(!collector.is_empty());

    let agy_prov2 = UsageProviderFactory::new(
        agy_cfg,
        vec![1u8; 32],
        stub_ports(),
        None,
        AdapterVersions {
            codex: "1".into(),
            grok: "1".into(),
            muse: "1".into(),
        },
        system_clock(),
    )
    .unwrap()
    .create()
    .unwrap();
    let fail_cfg = UsageProviderConfig::new("grok-fail", "Fail", "grok", "gk", None).unwrap();
    let mut c2 = UsageCollector::new(
        vec![
            agy_prov2,
            Box::new(FailingProvider {
                cfg: fail_cfg,
                code: "timeout".into(),
            }),
        ],
        poll_store.clone(),
        30.0,
        120.0,
        clk,
    )
    .unwrap();
    assert!(c2.run_once()); // handles refresh_once -> agy-primary
    *now_ref.lock().unwrap() = 200.0;
    let _ = c2.run_once();
    now_val = 300.0;
    *now_ref.lock().unwrap() = now_val;
    let _ = c2.run_once();
    assert!(!poll_store.recorded.lock().unwrap().is_empty());
    assert!(!poll_store.failed.lock().unwrap().is_empty());
}
