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
