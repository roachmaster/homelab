//! The mounted application policy is part of the installed executable's startup check.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::Path,
    process::Command,
};
use uuid::Uuid;

fn write_private(path: &Path, value: &Value) {
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(value.to_string().as_bytes())
        .unwrap();
}

#[test]
fn executable_loads_and_requires_the_selected_policy_during_config_check() {
    let root = std::env::temp_dir().join(format!("forge-origin-startup-{}", Uuid::new_v4()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let token_file = root.join("tokens.json");
    write_private(&token_file, &json!({"version":1,"tokens":[]}));
    let server = root.join("server.json");
    write_private(&server, &json!({"token_file":token_file}));
    let policy = root.join("policy.json");
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_forge-mcp-db"))
            .arg("--config")
            .arg(&server)
            .arg("--check-config")
            .env("FORGE_ACCESS_POLICY_FILE", &policy)
            .output()
            .unwrap()
    };
    let missing = check();
    assert_eq!(missing.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("Cloudflare Access application policy")
    );
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/cloudflare-access.json"
    ))
    .unwrap();
    write_private(&policy, &fixture["policy"]);
    let checked = check();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    assert_eq!(checked.stdout, b"config ok\n");
}
