//! Role and connection configuration validation.

use super::*;

#[test]
fn test_validate() {
    let config = PgConfig::new("owner");
    assert!(config.validate().is_ok());

    let config = PgConfig {
        owner: "".to_string(),
        ..PgConfig::new("owner")
    };
    assert!(config.validate().is_err());

    let config = PgConfig {
        port: 0,
        ..PgConfig::new("owner")
    };
    assert!(config.validate().is_err());

    let config = PgConfig {
        connect_timeout: Duration::from_millis(500),
        ..PgConfig::new("owner")
    };
    assert!(config.validate().is_ok());
}

#[test]
fn test_debug() {
    let config = PgConfig {
        password: Some("s3cret".to_string()),
        ..PgConfig::new("owner")
    };
    assert!(format!("{:?}", config).contains("<redacted>"));
    assert!(!format!("{:?}", config).contains("s3cret"));

    let config = PgConfig {
        password: None,
        ..PgConfig::new("owner")
    };
    assert!(format!("{:?}", config).contains("password: None"));
}
