//! Shared test-only composition. A ready typed port is selected before the app
//! is created. The unused SQL backend has an invalid DSN; no token is loaded.
use std::sync::Arc;

use forge_core::{bootstrap::Registry, provider::Factory};
use forge_mcp::db::{
    app::{Authenticator, McpApp},
    auth::{FailureLimiter, Principal},
    backend::Backend,
    config::{Config, OAuthConfig, RateLimit, TaskSubmitConfig},
    presence::PresenceConfig,
    task_read::{TaskReadClient, TaskReaderFactory},
};
use serde_json::{json, Value};

struct NoAmbientAuth;
impl Authenticator for NoAmbientAuth {
    fn authenticate(&self, _: &[(String, String)]) -> Option<Principal> {
        None
    }
    fn error(&self) -> Option<String> {
        None
    }
}

pub fn app(client: Arc<TaskReadClient>) -> McpApp {
    app_with_submit(client, None)
}

pub fn app_with_submit(
    client: Arc<TaskReadClient>,
    task_submit: Option<TaskSubmitConfig>,
) -> McpApp {
    let pending = Registry::new()
        .register(TaskReaderFactory::new(client).register().unwrap())
        .unwrap();
    let ((), factory) = pending.freeze().unwrap().into_factories();
    let reader = factory.create().unwrap();
    let config = Config {
        listen_host: "127.0.0.1".into(),
        listen_port: 0,
        allowed_hosts: Default::default(),
        allowed_origins: Default::default(),
        token_file: "unused".into(),
        dsn: "unselected".into(),
        dsn_password_file: None,
        max_rows: 100,
        default_page_size: 20,
        cursor_ttl_seconds: 300,
        max_offset: 1000,
        statement_timeout_ms: 100,
        max_cell_chars: 4000,
        max_response_bytes: 65536,
        max_concurrent_queries: 2,
        access: None,
        trust_cf_connecting_ip: false,
        rate_limit: RateLimit::default(),
        oauth: OAuthConfig::default(),
        presence: PresenceConfig::default(),
        postgres_admin: None,
        task_submit,
        task_control: None,
        drive_packet_notify: None,
    };
    McpApp::new(
        Arc::new(config),
        Arc::new(NoAmbientAuth),
        Backend::new("invalid-unselected-dsn".into(), 100),
        Arc::new(FailureLimiter::new(5, 60, 60, 60)),
    )
    .with_task_reader(reader)
}

pub fn principal(read: bool) -> Principal {
    Principal {
        token_id: "fixture".into(),
        name: "Fixture reader".into(),
        scopes: if read {
            ["read".into()].into()
        } else {
            Default::default()
        },
        subject: None,
    }
}

pub fn call(app: &McpApp, arguments: Value, principal: &Principal, id: i64) -> Value {
    let envelope = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {"name": "get_task", "arguments": arguments}
    });
    app.handle_rpc(&envelope, principal)
        .expect("request response")
}
