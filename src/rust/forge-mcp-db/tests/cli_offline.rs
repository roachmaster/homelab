use std::process::Command;

fn oauth_bin() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_forge-mcp-oauth"));
    c.env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1");
    c
}

fn tokens_bin() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_forge-mcp-tokens"));
    c.env("HOMELAB_MCP_TOKENS_ALLOW_NONROOT", "1");
    c
}

#[test]
fn forge_mcp_oauth_and_tokens_cli_offline_lifecycle() {
    let dir = std::env::temp_dir().join(format!("fmcp-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let clients = dir.join("clients.json");
    let operator = dir.join("operator.json");
    let db = dir.join("state.db");
    let secret = dir.join("client.secret");
    let op_pw = dir.join("operator.pw");

    assert!(!oauth_bin().arg("bad").output().unwrap().status.success());

    let create = oauth_bin()
        .args([
            "--clients-file",
            clients.to_str().unwrap(),
            "client",
            "create",
            "--name",
            "cli-test",
            "--secret-file",
            secret.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        create.status.success(),
        "{}",
        String::from_utf8_lossy(&create.stderr)
    );
    let cid = String::from_utf8_lossy(&create.stdout).trim().to_string();

    assert!(oauth_bin()
        .args([
            "--clients-file",
            clients.to_str().unwrap(),
            "client",
            "list",
            "--json"
        ])
        .output()
        .unwrap()
        .status
        .success());
    assert!(oauth_bin()
        .args([
            "--clients-file",
            clients.to_str().unwrap(),
            "client",
            "list"
        ])
        .output()
        .unwrap()
        .status
        .success());
    assert!(oauth_bin()
        .args([
            "--clients-file",
            clients.to_str().unwrap(),
            "client",
            "revoke",
            &cid
        ])
        .output()
        .unwrap()
        .status
        .success());

    let set_pw = oauth_bin()
        .args([
            "--operator-file",
            operator.to_str().unwrap(),
            "operator",
            "set-password",
            "--generate",
            op_pw.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        set_pw.status.success(),
        "{}",
        String::from_utf8_lossy(&set_pw.stderr)
    );

    let glist = oauth_bin()
        .args([
            "--state-db",
            db.to_str().unwrap(),
            "grant",
            "list",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        glist.status.success(),
        "{}",
        String::from_utf8_lossy(&glist.stderr)
    );

    // forge-mcp-tokens full CLI lifecycle
    let tfile = dir.join("tokens.json");
    let rot_out = dir.join("rot.token");
    assert!(!tokens_bin()
        .arg("unknown")
        .output()
        .unwrap()
        .status
        .success());

    let tc = tokens_bin()
        .args([
            "--file",
            tfile.to_str().unwrap(),
            "create",
            "--name",
            "dev",
            "--scope",
            "read",
        ])
        .output()
        .unwrap();
    assert!(
        tc.status.success(),
        "{}",
        String::from_utf8_lossy(&tc.stderr)
    );
    let listed = tokens_bin()
        .args(["--file", tfile.to_str().unwrap(), "list", "--json"])
        .output()
        .unwrap();
    assert!(listed.status.success());
    let rows: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let tid = rows[0]["id"].as_str().unwrap().to_string();

    assert!(tokens_bin()
        .args([
            "--file",
            tfile.to_str().unwrap(),
            "rotate",
            &tid,
            "--output",
            rot_out.to_str().unwrap()
        ])
        .output()
        .unwrap()
        .status
        .success());
    assert!(tokens_bin()
        .args(["--file", tfile.to_str().unwrap(), "revoke", &tid])
        .output()
        .unwrap()
        .status
        .success());
    assert!(tokens_bin()
        .args(["--file", tfile.to_str().unwrap(), "list"])
        .output()
        .unwrap()
        .status
        .success());

    let _ = std::fs::remove_dir_all(&dir);
}
