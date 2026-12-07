use super::*;
use crate::rpc::tests::{config as rpc_config, ports, FakeProcess};
use std::sync::Mutex;

struct FakeLease {
    cleanup_ok: bool,
    closed: Arc<Mutex<bool>>,
}

impl AuthLease for FakeLease {
    fn cleanup(&mut self) -> bool {
        self.cleanup_ok
    }

    fn close(&mut self) {
        *self.closed.lock().unwrap() = true;
    }
}

struct FakeStager {
    mode: &'static str,
    closed: Arc<Mutex<bool>>,
}

impl AuthStager for FakeStager {
    fn stage_auth(
        &self,
        _home: &Path,
        _uid: u32,
        destination: &Path,
    ) -> Result<Option<Box<dyn AuthLease>>, AuthStageFailure> {
        match self.mode {
            "none" => Ok(None),
            "cleanup_error" => Err(AuthStageFailure::Cleanup),
            _ => {
                std::fs::write(destination, b"{}").unwrap();
                Ok(Some(Box::new(FakeLease {
                    cleanup_ok: true,
                    closed: self.closed.clone(),
                })))
            }
        }
    }
}

fn muse_config(binary: PathBuf) -> MetadataProcessConfig {
    let mut config = rpc_config();
    config.binary = binary;
    config.code_home = None;
    config
}

fn write_binary() -> (PathBuf, String) {
    let path = std::env::temp_dir().join(format!("forge-usage-muse-test-{}", std::process::id()));
    std::fs::write(&path, b"fake muse binary").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let hex: String = Sha256::digest(b"fake muse binary")
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    (path, hex)
}

#[test]
fn read_happy_path_and_auth_required() {
    let (binary, digest) = write_binary();
    let closed = Arc::new(Mutex::new(false));
    let stager = Arc::new(FakeStager {
        mode: "ok",
        closed: closed.clone(),
    });
    let mut process = FakeProcess::with_lines(888, &[r#"{"schemaVersion": 1}"#]);
    process
        .events
        .push_back((StreamKind::Stdout, StreamEvent::Eof));
    process
        .events
        .push_back((StreamKind::Stderr, StreamEvent::Eof));
    let process_port = MuseUsageProcess::new(
        muse_config(binary.clone()),
        ports(vec![process]),
        stager,
        digest.clone(),
    )
    .unwrap();
    let value = process_port.read().unwrap();
    assert_eq!(value["schemaVersion"], serde_json::json!(1));
    assert!(*closed.lock().unwrap());

    let stager = Arc::new(FakeStager {
        mode: "none",
        closed: Arc::new(Mutex::new(false)),
    });
    let process_port = MuseUsageProcess::new(
        muse_config(binary.clone()),
        ports(vec![]),
        stager,
        digest.clone(),
    )
    .unwrap();
    assert_eq!(process_port.read().unwrap_err().code, "auth_required");

    let process_port = MuseUsageProcess::new(
        muse_config(binary.clone()),
        ports(vec![]),
        Arc::new(FakeStager {
            mode: "ok",
            closed: Arc::new(Mutex::new(false)),
        }),
        "0".repeat(64),
    )
    .unwrap();
    assert_eq!(process_port.read().unwrap_err().code, "unsupported_version");
    let _ = std::fs::remove_file(&binary);
}

#[test]
fn code_home_is_rejected() {
    let result = MuseUsageProcess::new(
        rpc_config(),
        ports(vec![]),
        Arc::new(FakeStager {
            mode: "ok",
            closed: Arc::new(Mutex::new(false)),
        }),
        "0".repeat(64),
    );
    assert!(result.is_err());
}
