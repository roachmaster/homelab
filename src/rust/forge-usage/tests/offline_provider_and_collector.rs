//! Offline integration coverage for `forge-usage` `UsageProviderFactory`, `UsageCollector`,
//! and validation edges.

use forge_usage::collector::{UsageCollector, UsagePollStore};
use forge_usage::provider::{
    AdapterVersions, UsageClock, UsageProviderConfig, UsageProviderFactory,
};
use forge_usage::rpc::{
    GroupSignal, HostSystem, MetadataProcess, MetadataProcessConfig, MetadataProcessFactory,
    ProcessPorts, ProviderFailure, ProviderResult, SpawnSpec, StreamEvent, StreamKind,
};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct NoopProc(VecDeque<(StreamKind, StreamEvent)>, Vec<u8>);
impl MetadataProcess for NoopProc {
    fn pid(&self) -> u32 {
        42
    }
    fn write_stdin(&mut self, bytes: &[u8]) -> ProviderResult<()> {
        self.1.extend_from_slice(bytes);
        Ok(())
    }
    fn close_stdin(&mut self) {}
    fn next_event(&mut self, _: Duration) -> Option<(StreamKind, StreamEvent)> {
        self.0.pop_front()
    }
    fn wait(&mut self, _: Duration) -> ProviderResult<i32> {
        Ok(0)
    }
    fn close_streams(&mut self) {}
}

struct ScriptedProcFactory(Mutex<VecDeque<ProviderResult<Box<dyn MetadataProcess>>>>);
impl MetadataProcessFactory for ScriptedProcFactory {
    fn spawn(&self, _spec: &SpawnSpec) -> ProviderResult<Box<dyn MetadataProcess>> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Err(ProviderFailure::unavailable()))
    }
}

struct NoopHost;
impl HostSystem for NoopHost {
    fn signal_group(&self, _: u32, _: GroupSignal) -> ProviderResult<()> {
        Ok(())
    }
    fn group_alive(&self, _: u32) -> bool {
        false
    }
    fn chown(&self, _: &std::path::Path, _: u32, _: u32) -> ProviderResult<()> {
        Ok(())
    }
}

#[derive(Default)]
struct FakePollStore {
    next: Mutex<Option<Value>>,
    fail_next: Mutex<bool>,
    recorded: Mutex<Vec<(String, i64, i64, Value)>>,
    failed: Mutex<Vec<(String, i64, i64, String)>>,
}

impl UsagePollStore for FakePollStore {
    fn begin_usage_poll(&self, _alias: &str) -> Result<Value, String> {
        if *self.fail_next.lock().unwrap() {
            return Err("db_down".into());
        }
        Ok(json!({"generation": 1, "configuration_epoch": 1}))
    }
    fn next_refresh(&self) -> Result<Option<Value>, String> {
        Ok(self.next.lock().unwrap().take())
    }
    fn record_usage(
        &self,
        alias: &str,
        generation: i64,
        epoch: i64,
        snapshot: &Value,
    ) -> Result<bool, String> {
        self.recorded
            .lock()
            .unwrap()
            .push((alias.into(), generation, epoch, snapshot.clone()));
        Ok(true)
    }
    fn fail_usage_poll(
        &self,
        alias: &str,
        generation: i64,
        epoch: i64,
        code: &str,
    ) -> Result<(), String> {
        self.failed
            .lock()
            .unwrap()
            .push((alias.into(), generation, epoch, code.into()));
        Ok(())
    }
}

fn ports(proc_factory: Arc<dyn MetadataProcessFactory>) -> Arc<ProcessPorts> {
    Arc::new(ProcessPorts {
        factory: proc_factory,
        system: Arc::new(NoopHost),
        sleep: Arc::new(|_| {}),
        euid: 1000,
        egid: 1000,
        own_pid: 99,
        own_pgid: 99,
    })
}

#[test]
fn usage_providers_and_collector_cover_snapshots_errors_and_refresh() {
    let clock: UsageClock = Arc::new(|| "2026-12-05T00:00:00Z".to_string());
    let hmac = vec![7u8; 32];
    let versions = AdapterVersions {
        codex: "codex-cli 0.1.0".into(),
        grok: "1.0.0".into(),
        muse: "1.0.0".into(),
    };
    let factory_ports = ports(Arc::new(ScriptedProcFactory(Mutex::new(VecDeque::from([
        Ok(Box::new(NoopProc(
            VecDeque::from([
                (
                    StreamKind::Stdout,
                    StreamEvent::Chunk(b"codex-cli 0.1.0\n".to_vec()),
                ),
                (StreamKind::Stdout, StreamEvent::Eof),
                (StreamKind::Stderr, StreamEvent::Eof),
            ]),
            vec![],
        )) as Box<dyn MetadataProcess>),
    ])))));

    assert!(UsageProviderConfig::new("bad alias!", "L", "antigravity", "m", None).is_err());
    assert!(UsageProviderConfig::new("agy", "L", "unknown", "m", None).is_err());
    assert!(UsageProviderConfig::new("codex", "L", "codex", "m", None).is_err());
    assert!(UsageProviderConfig::new("muse", "L", "muse", "m", None).is_err());

    let agy_cfg = UsageProviderConfig::new("agy", "Agy", "antigravity", "gemini", None).unwrap();
    let agy = UsageProviderFactory::new(
        agy_cfg,
        hmac.clone(),
        Arc::clone(&factory_ports),
        None,
        versions.clone(),
        Arc::clone(&clock),
    )
    .unwrap()
    .create()
    .unwrap();
    assert_eq!(
        agy.read_snapshot().unwrap()["snapshot_state"],
        json!("unknown")
    );
    assert!(!agy.manual_refresh_only());

    let grok_cfg = UsageProviderConfig::new("grok", "Grok", "grok", "grok-4", None).unwrap();
    let grok = UsageProviderFactory::new(
        grok_cfg,
        hmac.clone(),
        Arc::clone(&factory_ports),
        None,
        versions.clone(),
        Arc::clone(&clock),
    )
    .unwrap()
    .create()
    .unwrap();
    assert!(grok.manual_refresh_only());
    assert_eq!(
        grok.read_snapshot().unwrap()["snapshot_state"],
        json!("unknown")
    );

    // Codex provider with matching version probe (subsequent read fails cleanly -> Unavailable)
    let codex_proc = MetadataProcessConfig {
        binary: PathBuf::from("/usr/local/bin/codex"),
        home: PathBuf::from("/tmp/codex-home"),
        code_home: None,
        run_uid: None,
        run_gid: None,
        timeout_seconds: 5.0,
    };
    let codex_cfg =
        UsageProviderConfig::new("codex", "Codex", "codex", "gpt-5", Some(codex_proc)).unwrap();
    let codex = UsageProviderFactory::new(
        codex_cfg,
        hmac.clone(),
        Arc::clone(&factory_ports),
        None,
        versions,
        Arc::clone(&clock),
    )
    .unwrap()
    .create()
    .unwrap();
    let _ = codex.read_snapshot();

    // Short HMAC key rejected
    assert!(UsageProviderFactory::new(
        UsageProviderConfig::new("agy2", "A", "antigravity", "m", None).unwrap(),
        vec![1u8; 4],
        factory_ports,
        None,
        AdapterVersions {
            codex: "1".into(),
            grok: "1".into(),
            muse: "1".into(),
        },
        Arc::clone(&clock),
    )
    .is_err());

    let store = Arc::new(FakePollStore::default());
    let mono_clock: forge_usage::collector::CollectorClock = Arc::new(|| 100.0);
    assert!(UsageCollector::new(
        vec![],
        Arc::clone(&store) as Arc<dyn UsagePollStore>,
        30.0,
        60.0,
        Arc::clone(&mono_clock)
    )
    .is_err());
    let mut collector = UsageCollector::new(
        vec![agy, grok],
        Arc::clone(&store) as Arc<dyn UsagePollStore>,
        10.0,
        30.0,
        mono_clock,
    )
    .unwrap();
    assert!(collector.run_once());
    *store.next.lock().unwrap() = Some(json!({
        "refresh_id": "11111111-1111-4111-8111-111111111111",
        "profile_alias": "grok",
        "generation": 2,
        "configuration_epoch": 1
    }));
    assert!(collector.run_once());
    *store.fail_next.lock().unwrap() = true;
    assert!(!collector.run_once());
}
