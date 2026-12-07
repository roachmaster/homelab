//! Boot policy for strict validation, bounded OAuth degradation and presence failure.
use crate::db::{
    auth::{generate_token, token_hash},
    boot::assemble_gateway,
    config::{load_config, Config},
    http::test_support::oauth::write_private,
};
use serde_json::json;
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, sync::Arc};
use uuid::Uuid;

struct Files(PathBuf);

impl Files {
    fn config(&self) -> (Config, String) {
        let (id, token) = generate_token();
        let tokens = self.0.join("tokens.json");
        write_private(
            &tokens,
            json!({"version":1,"tokens":[{"id":id,"name":"boot.reader","sha256":token_hash(&token),"scopes":["read"],
        "created_at":"2020-01-01T00:00:00Z","expires_at":"2090-01-01T00:00:00Z"}]}),
        );
        let path = self.0.join("gateway");
        write_private(
            &path,
            json!({"token_file":tokens,"allowed_hosts":["gateway.fixture"]}),
        );
        (
            load_config(path.to_str().unwrap()).unwrap(),
            format!("Bearer {token}"),
        )
    }
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("forge-mcp-gateway-{}", Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
}
impl Drop for Files {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn an_unopenable_oauth_database_preserves_static_reads_only_in_serving_mode() {
    let files = Files::new();
    let (mut config, credential) = files.config();
    config.oauth.enabled = true;
    config.oauth.state_db = files.0.to_str().unwrap().into();
    config.oauth.clients_file = files.0.join("clients").to_str().unwrap().into();
    config.oauth.operator_file = files.0.join("operator").to_str().unwrap().into();
    let config = Arc::new(config);
    let mut warnings = Vec::new();
    let app =
        assemble_gateway(config.clone(), false, None, |s| warnings.push(s.to_owned())).unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("cannot open state database"));
    assert!(app.oauth.is_none());
    let principal = app
        .auth
        .authenticate(&[("Authorization".into(), credential)])
        .unwrap();
    assert_eq!(principal.name, "boot.reader");
    assert!(principal.has_scope("read"));
    assert!(app.auth.authenticate(&[]).is_none());
    let error = assemble_gateway(config, true, None, |s| panic!("unexpected diagnostic {s}"))
        .err()
        .unwrap();
    assert!(error.contains("cannot open state database"));
}

#[test]
fn unavailable_static_credentials_never_authenticate_and_fail_configuration_checks() {
    let files = Files::new();
    let (mut config, credential) = files.config();
    config.token_file = files.0.join("absent").to_str().unwrap().into();
    let config = Arc::new(config);
    let mut diagnostics = Vec::new();
    let app = assemble_gateway(config.clone(), false, None, |s| {
        diagnostics.push(s.to_owned())
    })
    .unwrap();
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].contains("token file problem"));
    assert!(app
        .auth
        .authenticate(&[("Authorization".into(), credential)])
        .is_none());
    assert!(
        assemble_gateway(config, true, None, |s| panic!("unexpected diagnostic {s}"))
            .err()
            .unwrap()
            .contains("token file problem")
    );
}
