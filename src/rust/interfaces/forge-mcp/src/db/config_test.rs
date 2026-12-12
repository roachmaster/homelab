use super::*;

fn load(raw: &str) -> Result<Config, ConfigError> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "forge-mcp-db-config-test-{}-{}.json",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::write(&path, raw).unwrap();
    let result = load_config(path.to_str().unwrap());
    let _ = std::fs::remove_file(&path);
    result
}

#[test]
fn defaults_apply() {
    let config = load("{}").unwrap();
    assert_eq!(config.listen_port, 8791);
    assert_eq!(config.max_rows, 500);
    assert!(!config.oauth.enabled);
    assert!(config.drive_packet_notify.is_none());
}

#[test]
fn rejects_unknown_and_non_loopback() {
    assert!(load(r#"{"bogus": 1}"#).is_err());
    assert!(load(r#"{"listen": "0.0.0.0:8791"}"#).is_err());
    assert!(load(r#"{"max_rows": 0}"#).is_err());
    assert!(load(r#"{"oauth": {"bogus": 1}}"#).is_err());
    let config =
        load(r#"{"oauth": {"enabled": true, "issuer": "https://mcp.example.com"}}"#).unwrap();
    assert!(config.oauth.enabled);
    assert!(load(r#"{"oauth": {"enabled": true, "issuer": "http://x.example"}}"#).is_err());
}

#[test]
fn kubernetes_listener_and_writer_require_explicit_private_configuration() {
    assert!(load(r#"{"listen":"0.0.0.0:8791","listen_mode":"kubernetes"}"#).is_err());
    let k3s = serde_json::json!({
        "listen": "0.0.0.0:8791",
        "listen_mode": "kubernetes",
        "dsn_password_file": "/db/reader-password",
        "postgres_admin": {
            "transport": "k3s",
            "dsn": "host=postgres.database.svc dbname=homelab user=writer",
            "password_file": "/db/writer-password",
            "grants": [{
                "subject":"static:aaaaaaaaaaaa",
                "target":{"schema":"mcp_api","table":"notes"},
                "destinations":["postgres.row.delete"]
            }]
        }
    });
    assert_eq!(load(&k3s.to_string()).unwrap().listen_host, "0.0.0.0");
    let mut external = k3s.clone();
    external["postgres_admin"]["dsn"] =
        "host=postgres.example.com dbname=homelab user=writer".into();
    assert!(load(&external.to_string()).is_err());
    let mut missing = k3s;
    missing["postgres_admin"]
        .as_object_mut()
        .unwrap()
        .remove("password_file");
    assert!(load(&missing.to_string()).is_err());
}

#[test]
fn task_submission_requires_static_scope_and_a_private_dispatch_transport() {
    assert!(load("{}").unwrap().task_submit.is_none());
    let mut config: Value = serde_json::from_str(include_str!(
        "../../../../../resources/deploy/mission-control/mcp-postgres/server.task-submit.example.json"
    ))
    .unwrap();
    assert!(load(&config.to_string()).unwrap().task_submit.is_some());
    config["task_submit"]["grants"][0]["subject"] = "oauth:hmcpc_0123456789abcdef".into();
    assert!(load(&config.to_string()).is_err());
    config["task_submit"]["grants"][0]["subject"] = "static:000000000001".into();
    config["task_submit"]["dispatch_url"] = "http://example.test/v1/dispatch".into();
    assert!(load(&config.to_string()).is_err());
}

#[test]
fn drive_packet_notify_accepts_static_or_oauth_grants_on_canonical_dispatch_only() {
    let mut cfg = serde_json::json!({
        "drive_packet_notify": {
            "dispatch_url": "http://127.0.0.1:18083/forge/v1/dispatch",
            "credential_file": "/run/credentials/drive-packet.token",
            "grants": [{
                "subject": "oauth:hmcpc_0123456789abcdef",
                "project_alias": "homelab",
                "allowed_kinds": ["plan", "candidate_test", "pull_request"]
            }]
        }
    });
    assert!(load(&cfg.to_string())
        .unwrap()
        .drive_packet_notify
        .is_some());
    cfg["drive_packet_notify"]["dispatch_url"] = "http://127.0.0.1:18083/v1/dispatch".into();
    assert!(load(&cfg.to_string()).is_err());
}
