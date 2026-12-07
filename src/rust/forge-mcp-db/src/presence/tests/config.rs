use super::super::{validate_config, PresenceConfig};

#[test]
fn defaults_and_validation() {
    assert_eq!(validate_config(None).unwrap(), PresenceConfig::default());
    let bad = serde_json::json!({"subjects": {"bogus": {"agent_id": "a", "label": "A"}}});
    assert!(validate_config(Some(&bad)).is_err());
    let good = serde_json::json!({
        "enabled": true,
        "subjects": {"static:0123456789ab": {"agent_id": "claude", "label": "Claude"}}
    });
    let config = validate_config(Some(&good)).unwrap();
    assert!(config.enabled);
    assert_eq!(config.subjects.len(), 1);
}
