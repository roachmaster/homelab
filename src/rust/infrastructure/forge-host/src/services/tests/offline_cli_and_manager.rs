use forge_clients::process::{ExitStatus, ProcessError, ProcessRequest, ProcessResponse};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_host::services::boot::{
    register, register_with, BootError, Config as BootConfig, Factories, ServiceRequest,
    ServiceResponse, GROUP_ID,
};
use forge_host::services::manager::{
    listeners, load_inventory, subprocess_request, subprocess_run_with, Service,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);
impl TempDir {
    fn new() -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "forge-services-test-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bin_cmd(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null());
    if let Ok(profile) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    cmd
}

const VALID_INVENTORY: &str = r#"components:
  - id: forge-mcp-db
    placement: mission-control
    service: forge-mcp-db.service
    listener: 127.0.0.1:8081
    lifecycle:
      drop_ins:
        - 10-env.conf
  - id: external-runner
    placement: worker-box
"#;

#[test]
fn cli_list_and_fail_closed_lifecycle_commands_exercise_binary() {
    let dir = TempDir::new().unwrap();
    let inv = dir.path().join("inventory.yaml");
    fs::write(&inv, VALID_INVENTORY).unwrap();

    let list = bin_cmd(env!("CARGO_BIN_EXE_forge-services"))
        .env("FORGE_SERVICES_INVENTORY", &inv)
        .args(["list"])
        .output()
        .unwrap();
    assert!(
        list.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list.stderr)
    );
    let stdout = String::from_utf8_lossy(&list.stdout);
    assert!(stdout.contains("forge-mcp-db"));

    for bad_args in [
        &["unknown-cmd"][..],
        &["install"][..],
        &["install", "missing-id"][..],
        &["install", "external-runner"][..],
        &["update", "external-runner"][..],
        &["delete", "external-runner"][..],
    ] {
        let out = bin_cmd(env!("CARGO_BIN_EXE_forge-services"))
            .env("FORGE_SERVICES_INVENTORY", &inv)
            .args(bad_args)
            .output()
            .unwrap();
        assert!(!out.status.success(), "expected failure for {bad_args:?}");
    }

    let missing_inv = bin_cmd(env!("CARGO_BIN_EXE_forge-services"))
        .env(
            "FORGE_SERVICES_INVENTORY",
            dir.path().join("does-not-exist.yaml"),
        )
        .args(["list"])
        .output()
        .unwrap();
    assert!(!missing_inv.status.success());
}

#[derive(Clone)]
struct FakeProc {
    code: i32,
}

impl IoClient for FakeProc {
    type Request = ProcessRequest;
    type Response = ProcessResponse;
    type Error = ProcessError;

    fn execute(&self, _req: ProcessRequest) -> Result<ProcessResponse, ProcessError> {
        Ok(ProcessResponse {
            status: ExitStatus::Exited(self.code),
            stdout: b"ok\n".to_vec(),
            stderr: Vec::new(),
            timed_out: false,
            stdout_truncated: false,
            stderr_truncated: false,
            cleanup_confirmed: true,
        })
    }
}

#[test]
fn inventory_validation_subprocess_client_and_boot_registration_work_offline() {
    let dir = TempDir::new().unwrap();
    let valid_path = dir.path().join("valid.yaml");
    fs::write(&valid_path, VALID_INVENTORY).unwrap();
    let components = load_inventory(&valid_path).unwrap();
    assert_eq!(components.len(), 2);

    let mc = components.get("forge-mcp-db").unwrap();
    assert_eq!(listeners(mc), vec!["127.0.0.1:8081"]);
    let svc = Service::from_component(mc).unwrap();
    assert_eq!(svc.unit, "forge-mcp-db.service");
    assert_eq!(svc.drop_ins, vec!["10-env.conf"]);

    let ext = components.get("external-runner").unwrap();
    assert!(Service::from_component(ext).is_err());

    for bad_yaml in [
        "other: 1\n",
        "components:\n  - id: a\n    placement: mc\n  - id: a\n    placement: mc\n",
        "components:\n  - id: a\n    placement: mc\n    listener: badport\n",
        "components:\n  - id: a\n    placement: mc\n    listener: :8080\n",
        "components:\n  - id: a\n    placement: mc\n    listener: 127.0.0.1:99999\n",
        "components:\n  - id: a\n    placement: mc\n    listener: 127.0.0.1:8080\n  - id: b\n    placement: mc\n    listener: 127.0.0.1:8080\n",
    ] {
        let p = dir.path().join("bad.yaml");
        fs::write(&p, bad_yaml).unwrap();
        assert!(load_inventory(&p).is_err());
    }

    let req = subprocess_request(&["systemctl".into(), "status".into()]);
    assert_eq!(req.argv, vec!["systemctl", "status"]);
    assert_eq!(
        subprocess_run_with(&FakeProc { code: 0 }, &["echo".into()]).unwrap(),
        "ok\n"
    );
    assert!(subprocess_run_with(&FakeProc { code: 1 }, &["false".into()]).is_err());

    let cfg = BootConfig::new(dir.path(), &valid_path);
    let group = register(cfg.clone()).unwrap();
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories): ((), Factories) = frozen.into_factories();
    assert_eq!(GROUP_ID, "forge.services");
    let client = factories.manager.create().unwrap();
    let loaded = client
        .execute(ServiceRequest::LoadInventory { path: valid_path })
        .unwrap();
    assert!(matches!(loaded, ServiceResponse::Inventory(map) if map.len() == 2));

    #[derive(Clone)]
    struct StubSvcClient;
    impl IoClient for StubSvcClient {
        type Request = ServiceRequest;
        type Response = ServiceResponse;
        type Error = BootError;
        fn execute(&self, _req: ServiceRequest) -> Result<ServiceResponse, BootError> {
            Ok(ServiceResponse::Output("ok".into()))
        }
    }
    let reg2 = register_with(cfg, StubSvcClient).unwrap();
    let frozen2 = Registry::new().register(reg2).unwrap().freeze().unwrap();
    let _ = frozen2.into_factories();
}
