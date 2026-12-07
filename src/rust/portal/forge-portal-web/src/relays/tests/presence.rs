use crate::relays::presence::{McpPresenceConfig, PresenceReaderFactory};
use forge_core::provider::Factory;
#[test]
fn recipe_selection_is_effect_free_and_rejects_external_destinations() {
    let valid = McpPresenceConfig {
        endpoint: "127.0.0.1:8791".parse().unwrap(),
        token_file: "/nonexistent/forge-presence-reader-token".into(),
    };
    assert!(valid.validate().is_ok());
    let recipe = PresenceReaderFactory::new(&valid); // no file read or connection
    assert!(recipe.create().is_err());
    for endpoint in ["0.0.0.0:8791", "192.0.2.1:8791", "127.0.0.1:0"] {
        assert!(McpPresenceConfig {
            endpoint: endpoint.parse().unwrap(),
            ..valid.clone()
        }
        .validate()
        .is_err());
    }
    assert!(McpPresenceConfig {
        token_file: "relative-token".into(),
        ..valid
    }
    .validate()
    .is_err());
}
