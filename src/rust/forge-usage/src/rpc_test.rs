use super::*;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct FakeProcess {
    pub pid: u32,
    pub events: VecDeque<(StreamKind, StreamEvent)>,
    pub sent: Vec<Vec<u8>>,
    pub wait_status: i32,
    pub stdin_closed: bool,
    pub streams_closed: bool,
}

impl FakeProcess {
    pub fn with_lines(pid: u32, lines: &[&str]) -> FakeProcess {
        let mut events = VecDeque::new();
        for line in lines {
            let mut bytes = line.as_bytes().to_vec();
            bytes.push(b'\n');
            events.push_back((StreamKind::Stdout, StreamEvent::Chunk(bytes)));
        }
        FakeProcess {
            pid,
            events,
            sent: Vec::new(),
            wait_status: 0,
            stdin_closed: false,
            streams_closed: false,
        }
    }
}

impl MetadataProcess for FakeProcess {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn write_stdin(&mut self, bytes: &[u8]) -> ProviderResult<()> {
        self.sent.push(bytes.to_vec());
        Ok(())
    }

    fn close_stdin(&mut self) {
        self.stdin_closed = true;
    }

    fn next_event(&mut self, _timeout: Duration) -> Option<(StreamKind, StreamEvent)> {
        self.events.pop_front()
    }

    fn wait(&mut self, _timeout: Duration) -> ProviderResult<i32> {
        Ok(self.wait_status)
    }

    fn close_streams(&mut self) {
        self.streams_closed = true;
    }
}

pub struct FakeFactory {
    pub processes: Mutex<VecDeque<FakeProcess>>,
    pub specs: Mutex<Vec<SpawnSpec>>,
}

impl MetadataProcessFactory for FakeFactory {
    fn spawn(&self, spec: &SpawnSpec) -> ProviderResult<Box<dyn MetadataProcess>> {
        self.specs.lock().unwrap().push(spec.clone());
        self.processes
            .lock()
            .unwrap()
            .pop_front()
            .map(|process| Box::new(process) as Box<dyn MetadataProcess>)
            .ok_or_else(ProviderFailure::unavailable)
    }
}

pub struct FakeSystem {
    pub signals: Mutex<Vec<(u32, GroupSignal)>>,
    pub alive: bool,
}

impl HostSystem for FakeSystem {
    fn signal_group(&self, pid: u32, signal: GroupSignal) -> ProviderResult<()> {
        self.signals.lock().unwrap().push((pid, signal));
        Ok(())
    }

    fn group_alive(&self, _pid: u32) -> bool {
        self.alive
    }

    fn chown(&self, _path: &Path, _uid: u32, _gid: u32) -> ProviderResult<()> {
        Ok(())
    }
}

pub fn ports(processes: Vec<FakeProcess>) -> Arc<ProcessPorts> {
    Arc::new(ProcessPorts {
        factory: Arc::new(FakeFactory {
            processes: Mutex::new(processes.into()),
            specs: Mutex::new(Vec::new()),
        }),
        system: Arc::new(FakeSystem {
            signals: Mutex::new(Vec::new()),
            alive: false,
        }),
        sleep: Arc::new(|_| {}),
        euid: 1000,
        egid: 1000,
        own_pid: 4242,
        own_pgid: 4242,
    })
}

pub fn config() -> MetadataProcessConfig {
    MetadataProcessConfig::new(
        PathBuf::from("/opt/codex/codex"),
        PathBuf::from("/home/worker"),
        Some(PathBuf::from("/home/worker/.codex")),
        None,
        None,
        15.0,
    )
    .unwrap()
}

#[test]
fn config_validation() {
    assert!(MetadataProcessConfig::new(
        PathBuf::from("relative/codex"),
        PathBuf::from("/home/worker"),
        None,
        None,
        None,
        15.0,
    )
    .is_err());
    assert!(MetadataProcessConfig::new(
        PathBuf::from("/opt/codex"),
        PathBuf::from("/home/worker"),
        None,
        Some(1000),
        None,
        15.0,
    )
    .is_err());
    assert!(MetadataProcessConfig::new(
        PathBuf::from("/opt/codex"),
        PathBuf::from("/home/worker"),
        None,
        Some(0),
        Some(0),
        15.0,
    )
    .is_err());
    assert!(MetadataProcessConfig::new(
        PathBuf::from("/opt/codex"),
        PathBuf::from("/home/worker"),
        None,
        None,
        None,
        31.0,
    )
    .is_err());
    let environment = config().environment();
    assert!(environment
        .iter()
        .any(|(key, value)| key == "CODEX_HOME" && value == "/home/worker/.codex"));
    assert!(!environment.iter().any(|(key, _)| key.contains("TOKEN")));
}

#[test]
fn strict_json_rejects_duplicates() {
    assert!(parse_strict_json(br#"{"a": 1, "a": 2}"#).is_none());
    assert!(parse_strict_json(br#"{"a": 1}"#).is_some());
    assert!(parse_strict_json(b"NaN").is_none());
    assert!(parse_strict_json(b"{} trailing").is_none());
}

#[test]
fn version_flow() {
    let rpc = CodexMetadataRPC::new(
        config(),
        ports(vec![FakeProcess::with_lines(777, &["codex-cli 0.5.1"])]),
    );
    assert_eq!(rpc.version().unwrap(), "0.5.1");
    let rpc = CodexMetadataRPC::new(
        config(),
        ports(vec![FakeProcess::with_lines(777, &["something else"])]),
    );
    assert_eq!(rpc.version().unwrap_err().code, "unsupported_version");
}

#[test]
fn read_flow_binds_account() {
    let lines = vec![
        r#"{"id": 1, "result": {}}"#,
        r#"{"method": "server/request", "id": 99, "params": {}}"#,
        r#"{"id": 2, "result": {"account": {"type": "chatgpt", "id": "a1"}}}"#,
        r#"{"id": 3, "result": {"accountId": "a1"}}"#,
        r#"{"id": 4, "error": {"code": -1}}"#,
        r#"{"id": 5, "result": {"accountId": "a1"}}"#,
    ];
    let rpc = CodexMetadataRPC::new(config(), ports(vec![FakeProcess::with_lines(777, &lines)]));
    let result = rpc.read().unwrap();
    assert_eq!(result["quota"]["accountId"], json!("a1"));
    // The unavailable usage read degrades to null activity.
    assert_eq!(result["activity"], Value::Null);
}

#[test]
fn read_requires_auth() {
    let lines = vec![
        r#"{"id": 1, "result": {}}"#,
        r#"{"id": 2, "result": {"account": null}}"#,
    ];
    let rpc = CodexMetadataRPC::new(config(), ports(vec![FakeProcess::with_lines(777, &lines)]));
    assert_eq!(rpc.read().unwrap_err().code, "auth_required");
}
