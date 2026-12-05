//! Exercises worker store selection and protected credential intake before startup.

use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "forge-gpu-config-{}-{stamp}-{seq}",
            std::process::id()
        ));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, name: &str, body: impl AsRef<[u8]>) -> OsString {
        let path = self.0.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        path.into_os_string()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn check_rejection(vars: &BTreeMap<&str, OsString>, expected: &str) {
    let Err(error) = prepare(|name| vars.get(name).cloned()) else {
        panic!("rejected configuration prepared a worker");
    };
    assert_eq!(error, expected);
}

#[test]
fn missing_ambiguous_and_invalid_worker_settings_stop_before_startup() {
    let fixture = Fixture::new();
    let mut vars = BTreeMap::new();
    check_rejection(&vars, "Missing model credential path");
    vars.insert("FORGE_WORKER_MODEL_TOKEN_FILE", "relative.token".into());
    check_rejection(&vars, "Expected absolute credential path");
    vars.insert(
        "FORGE_WORKER_MODEL_TOKEN_FILE",
        fixture.write("empty", b"  "),
    );
    check_rejection(&vars, "Empty credential file");
    vars.insert(
        "FORGE_WORKER_MODEL_TOKEN_FILE",
        fixture.write("binary", [0xff]),
    );
    check_rejection(&vars, "Invalid credential file");
    vars.insert(
        "FORGE_WORKER_MODEL_TOKEN_FILE",
        fixture.write("short", b"abcd"),
    );
    check_rejection(&vars, "Invalid model credential");
    vars.insert(
        "FORGE_WORKER_MODEL_TOKEN_FILE",
        fixture.write("model", TOKEN),
    );
    vars.insert("FORGE_WORKER_MODEL_PORT", "0".into());
    check_rejection(&vars, "Invalid FORGE_WORKER_MODEL_PORT");
    vars.remove("FORGE_WORKER_MODEL_PORT");
    check_rejection(&vars, "Missing GPU passfile");
    vars.insert("FORGE_PG_PROXY_URL", "http://127.0.0.1:18090".into());
    check_rejection(&vars, "GPU proxy requires URL and token file together");
}

#[test]
fn selects_proxy_or_passfile_store_without_connecting_during_preparation() {
    let fixture = Fixture::new();
    let mut vars = BTreeMap::from([
        (
            "FORGE_WORKER_MODEL_TOKEN_FILE",
            fixture.write("model", format!("{TOKEN}\n")),
        ),
        ("FORGE_PG_PROXY_URL", "http://127.0.0.1:18090".into()),
        (
            "FORGE_PG_PROXY_TOKEN_FILE",
            fixture.write("proxy", b"fixture-proxy-token"),
        ),
        ("FORGE_WORKER_MODEL_PORT", "18091".into()),
    ]);
    let runtime = prepare(|name| vars.get(name).cloned()).unwrap();
    assert_eq!(runtime.token, TOKEN);
    assert_eq!(runtime.model_port, 18091);

    vars.remove("FORGE_PG_PROXY_URL");
    vars.remove("FORGE_PG_PROXY_TOKEN_FILE");
    vars.remove("FORGE_WORKER_MODEL_PORT");
    vars.insert(
        "PGPASSFILE",
        fixture.write(
            "pgpass",
            b"127.0.0.1:15432:forge_agent:forge_gpu_worker:fixture\n",
        ),
    );
    let runtime = prepare(|name| vars.get(name).cloned()).unwrap();
    assert_eq!(runtime.token, TOKEN);
    assert_eq!(runtime.model_port, 18080);
}
