use forge_mcp::db::auth::{BearerTokenAuth, FailureLimiter};
use forge_mcp::db::boot::{
    assemble_gateway, FileTokenStore, TokenStoreRequest, TokenStoreResponse,
};
use forge_mcp::db::config::load_config;
use forge_mcp::db::oauth::OAuthServer;
use std::fs;
use std::os::unix::fs::PermissionsExt;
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
            "forge-mcp-db-test-{}-{nanos}-{seq}",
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

#[test]
fn oauth_cli_manages_clients_operator_passwords_and_grants_offline() {
    let dir = TempDir::new().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let clients_file = dir.path().join("clients.json");
    let operator_file = dir.path().join("operator.json");
    let state_db = dir.path().join("oauth-state.sqlite");
    let secret_file = dir.path().join("client.env");
    let gen_pass = dir.path().join("op.pass");
    let manual_pass = dir.path().join("manual.pass");
    fs::write(&manual_pass, "correct-horse-battery-staple\n").unwrap();
    fs::set_permissions(&manual_pass, fs::Permissions::from_mode(0o600)).unwrap();

    // Missing/invalid usage fails closed
    let bad = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args(["badcmd"])
        .output()
        .unwrap();
    assert!(!bad.status.success());

    // Create client
    let out = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args([
            "--clients-file",
            clients_file.to_str().unwrap(),
            "--operator-file",
            operator_file.to_str().unwrap(),
            "--state-db",
            state_db.to_str().unwrap(),
            "client",
            "create",
            "--name",
            "offline-test-client",
            "--secret-file",
            secret_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let client_id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(client_id.starts_with("hmcpc_"));
    assert!(secret_file.exists());

    // List clients (JSON and plain)
    let list_json = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args([
            "--clients-file",
            clients_file.to_str().unwrap(),
            "client",
            "list",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(list_json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&list_json.stdout).unwrap();
    assert_eq!(parsed.as_array().unwrap().len(), 1);

    let list_plain = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args([
            "--clients-file",
            clients_file.to_str().unwrap(),
            "client",
            "list",
        ])
        .output()
        .unwrap();
    assert!(list_plain.status.success());

    // Revoke client and re-revoke (idempotent path)
    for _ in 0..2 {
        let rev = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
            .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
            .args([
                "--clients-file",
                clients_file.to_str().unwrap(),
                "client",
                "revoke",
                &client_id,
            ])
            .output()
            .unwrap();
        assert!(
            rev.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&rev.stderr)
        );
    }

    // Operator password: generate & password-file
    let gen = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args([
            "--operator-file",
            operator_file.to_str().unwrap(),
            "operator",
            "set-password",
            "--username",
            "leonardo",
            "--generate",
            gen_pass.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        gen.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&gen.stderr)
    );

    let set_pw = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args([
            "--operator-file",
            operator_file.to_str().unwrap(),
            "operator",
            "set-password",
            "--username",
            "leonardo",
            "--password-file",
            manual_pass.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(set_pw.status.success());

    // Initialize OAuth SQLite state database via load_config + OAuthServer, then list/revoke grants
    let cfg_path = dir.path().join("mcp-db-cfg.json");
    let tokens_path = dir.path().join("tokens.json");
    fs::write(&tokens_path, r#"{"version":1,"tokens":[]}"#).unwrap();
    fs::set_permissions(&tokens_path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(
        &cfg_path,
        serde_json::json!({
            "token_file": tokens_path.to_str().unwrap(),
            "dsn": "postgresql://mcp_ro@127.0.0.1:5432/homelab",
            "oauth": {
                "enabled": true,
                "issuer": "https://mcp.example.test",
                "state_db": state_db.to_str().unwrap(),
                "clients_file": clients_file.to_str().unwrap(),
                "operator_file": operator_file.to_str().unwrap()
            }
        })
        .to_string(),
    )
    .unwrap();
    let cfg = load_config(cfg_path.to_str().unwrap()).unwrap();
    let server = OAuthServer::new(&cfg.oauth).unwrap();
    assert!(server.problems().is_empty(), "{:?}", server.problems());

    let glist = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args([
            "--state-db",
            state_db.to_str().unwrap(),
            "grant",
            "list",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        glist.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&glist.stderr)
    );

    let glist_plain = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args(["--state-db", state_db.to_str().unwrap(), "grant", "list"])
        .output()
        .unwrap();
    assert!(glist_plain.status.success());

    let rev_client = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-oauth"))
        .env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1")
        .args([
            "--state-db",
            state_db.to_str().unwrap(),
            "grant",
            "revoke-client",
            "--client-id",
            &client_id,
        ])
        .output()
        .unwrap();
    assert!(rev_client.status.success());
}

#[test]
fn tokens_and_db_binaries_fail_closed_on_invalid_cli_and_gateway_assembles() {
    let bad_tokens = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-tokens"))
        .args(["--help"])
        .output()
        .unwrap();
    assert!(!bad_tokens.status.success());

    let bad_db = bin_cmd(env!("CARGO_BIN_EXE_forge-mcp-db"))
        .args(["--config", "/nonexistent/mcp-db-config.yaml"])
        .output()
        .unwrap();
    assert!(!bad_db.status.success());

    // Gateway + FileTokenStore offline assembly check
    let dir = TempDir::new().unwrap();
    let tokens_path = dir.path().join("tokens.json");
    fs::write(&tokens_path, r#"{"version":1,"tokens":[]}"#).unwrap();
    fs::set_permissions(&tokens_path, fs::Permissions::from_mode(0o600)).unwrap();

    let store = FileTokenStore::new(tokens_path.clone());
    assert!(matches!(
        forge_core::io_client::IoClient::execute(&store, TokenStoreRequest::LoadDocument),
        Ok(TokenStoreResponse::Document(_))
    ));
    assert!(matches!(
        forge_core::io_client::IoClient::execute(
            &store,
            TokenStoreRequest::VerifyToken("invalid".into())
        ),
        Ok(TokenStoreResponse::Principal(None))
    ));

    let bearer = BearerTokenAuth::new(&tokens_path);
    assert!(bearer.error().is_none());
    let limiter = FailureLimiter::new(5, 60, 60, 100);
    let _ = limiter;

    let cfg_path = dir.path().join("gw-cfg.json");
    fs::write(
        &cfg_path,
        serde_json::json!({
            "token_file": tokens_path.to_str().unwrap(),
            "dsn": "postgresql://mcp_ro@127.0.0.1:5432/homelab"
        })
        .to_string(),
    )
    .unwrap();
    let cfg = load_config(cfg_path.to_str().unwrap()).unwrap();
    let mut warnings = Vec::new();
    let app = assemble_gateway(std::sync::Arc::new(cfg), false, None, |w| {
        warnings.push(w.to_owned())
    });
    assert!(app.is_ok(), "unexpected error on offline gateway assembly");
    let _ = Path::new("/tmp");
}
