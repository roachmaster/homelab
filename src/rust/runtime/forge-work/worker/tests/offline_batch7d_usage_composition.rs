use forge_usage::collector::UsagePollStore;
use forge_work::worker::config::parse_config;
use forge_work::worker::usage_composition::{create_worker_usage_collector, usage_process_ports};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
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
            "forge-ww-usage-7d-{}-{nanos}-{seq}",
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

struct FakeUsageStore;
impl UsagePollStore for FakeUsageStore {
    fn begin_usage_poll(&self, profile_alias: &str) -> Result<Value, String> {
        Ok(json!({"profile_alias": profile_alias, "generation": 1, "configuration_epoch": 1}))
    }
    fn next_refresh(&self) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn record_usage(&self, _: &str, _: i64, _: i64, _: &Value) -> Result<bool, String> {
        Ok(true)
    }
    fn fail_usage_poll(&self, _: &str, _: i64, _: i64, _: &str) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn create_worker_usage_collector_composes_providers_for_current_uid_and_rejects_wrong_uid() {
    let dir = TempDir::new().unwrap();
    let key_file = dir.path().join("hmac.key");
    fs::write(&key_file, b"0123456789abcdef0123456789abcdef").unwrap();
    fs::set_permissions(&key_file, fs::Permissions::from_mode(0o600)).unwrap();

    let repo = dir.path().join("repo");
    let home = dir.path().join("home");
    let bin_codex = dir.path().join("codex");
    let bin_agy = dir.path().join("agy");
    let bin_muse = dir.path().join("muse");
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&home).unwrap();
    for b in [&bin_codex, &bin_agy, &bin_muse] {
        fs::write(b, "#!/bin/sh\necho '{\"version\":\"1.0\"}'\n").unwrap();
        fs::set_permissions(b, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let uid = nix::unistd::geteuid().as_raw();
    let gid = nix::unistd::getegid().as_raw();
    let cfg_without_usage = parse_config(&json!({
        "worker_id": "w-usage",
        "owner": "forge",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "u", "uid": uid, "gid": gid, "home": home.to_str().unwrap()},
        "workspace_root": dir.path().join("ws").to_str().unwrap(),
        "state_root": dir.path().join("st").to_str().unwrap(),
        "projects": {"homelab": repo.to_str().unwrap()},
        "profiles": {"codex-a": {"backend": "codex", "model": "gpt-5", "modes": ["plan"]}},
        "binaries": {"codex": bin_codex.to_str().unwrap()},
    }))
    .unwrap();
    assert!(
        create_worker_usage_collector(&cfg_without_usage, Arc::new(FakeUsageStore))
            .unwrap()
            .is_none()
    );

    let mut cfg_with_usage = parse_config(&json!({
        "worker_id": "w-usage",
        "owner": "forge",
        "database": {"host": "/run/postgresql", "port": 5432, "name": "forge_agent", "user": "forge_coding_worker"},
        "account": {"user": "u", "uid": uid, "gid": gid, "home": home.to_str().unwrap()},
        "workspace_root": dir.path().join("ws").to_str().unwrap(),
        "state_root": dir.path().join("st").to_str().unwrap(),
        "projects": {"homelab": repo.to_str().unwrap()},
        "profiles": {
            "codex-a": {"backend": "codex", "model": "gpt-5", "modes": ["plan"]},
            "agy-a": {"backend": "antigravity", "model": "gemini-3", "modes": ["review"]},
        },
        "usage_only_profiles": {
            "muse-u": {"backend": "muse", "model": "claude-4", "binary": bin_muse.to_str().unwrap()},
        },
        "binaries": {"codex": bin_codex.to_str().unwrap(), "antigravity": bin_agy.to_str().unwrap()},
        "usage": {"hmac_key_file": key_file.to_str().unwrap(), "interval_seconds": 60},
    }))
    .unwrap();

    let ports = usage_process_ports();
    assert_eq!(ports.euid, uid);

    let collector =
        create_worker_usage_collector(&cfg_with_usage, Arc::new(FakeUsageStore)).unwrap();
    assert!(collector.is_some());

    // Wrong uid rejected when euid != 0.
    if uid != 0 {
        cfg_with_usage.account.uid = uid + 1;
        assert!(create_worker_usage_collector(&cfg_with_usage, Arc::new(FakeUsageStore)).is_err());
    }
}
