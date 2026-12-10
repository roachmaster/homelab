//! Cursor binding and result budgets over a local MCP application.

use super::super::protocol::ResultView;
use super::super::{Authenticator, McpApp};
use crate::db::auth::{FailureLimiter, Principal};
use crate::db::backend::{Backend, Cell};
use crate::db::config::{Config, OAuthConfig, RateLimit};
use crate::db::presence::PresenceConfig;
use crate::db::util::hmac_sha256;
use serde_json::{json, Value};
use std::sync::Arc;

struct NoAuth;
impl Authenticator for NoAuth {
    fn authenticate(&self, _: &[(String, String)]) -> Option<Principal> {
        panic!("page formatting must use the admitted principal")
    }

    fn error(&self) -> Option<String> {
        None
    }
}

fn page_app() -> McpApp {
    McpApp::new(
        Arc::new(Config {
            access: None,
            listen_host: "127.0.0.1".into(),
            listen_port: 0,
            allowed_hosts: Default::default(),
            allowed_origins: Default::default(),
            token_file: "unused".into(),
            dsn: "unused".into(),
            dsn_password_file: None,
            max_rows: 100,
            default_page_size: 20,
            cursor_ttl_seconds: 300,
            max_offset: 8,
            statement_timeout_ms: 100,
            max_cell_chars: 1000,
            max_response_bytes: 600,
            max_concurrent_queries: 2,
            trust_cf_connecting_ip: false,
            rate_limit: RateLimit::default(),
            oauth: OAuthConfig::default(),
            presence: PresenceConfig::default(),
            postgres_admin: None,
            task_submit: None,
            task_control: None,
            drive_packet_notify: None,
        }),
        Arc::new(NoAuth),
        Backend::new("invalid-unselected-dsn".into(), 100),
        Arc::new(FailureLimiter::new(5, 60, 60, 60)),
    )
}

fn reader(id: &str) -> Principal {
    Principal {
        token_id: id.into(),
        name: "Fixture reader".into(),
        scopes: ["read".into()].into(),
        subject: None,
    }
}

#[test]
fn signed_cursor_is_bound_to_the_same_principal_and_arguments() {
    let app = page_app();
    let arguments = json!(["SELECT 1", 20]);
    let binding = app.binding("query", &reader("fixture-a"), &arguments);
    let token = app.make_cursor(&binding, 5);
    assert_eq!(app.read_cursor(Some(&json!(token)), &binding).unwrap(), 5);
    assert_eq!(app.read_cursor(None, &binding).unwrap(), 0);
    assert_eq!(app.read_cursor(Some(&Value::Null), &binding).unwrap(), 0);

    for other in [
        app.binding("query", &reader("fixture-b"), &arguments),
        app.binding("query", &reader("fixture-a"), &json!(["SELECT 1", 40])),
        app.binding("list_tables", &reader("fixture-a"), &arguments),
    ] {
        assert_eq!(
            app.read_cursor(Some(&json!(token)), &other).unwrap_err().0,
            "cursor does not match this request; resend the same arguments with it"
        );
    }
    let (payload, _) = token.split_once('.').unwrap();
    let broken = json!(format!("{payload}.AA"));
    assert_eq!(
        app.read_cursor(Some(&broken), &binding).unwrap_err().0,
        "invalid or expired cursor (cursors do not survive a server restart)"
    );
    assert_eq!(
        page_app()
            .read_cursor(Some(&json!(token)), &binding)
            .unwrap_err()
            .0,
        "invalid or expired cursor (cursors do not survive a server restart)"
    );
}

#[test]
fn signed_expired_and_out_of_range_cursors_are_rejected() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

    let app = page_app();
    let binding = app.binding("list_tables", &reader("fixture"), &json!(["public", 10]));
    let payload = json!({"v":1,"b":binding,"o":1,"e":0}).to_string();
    let mac = hmac_sha256(&app.cursor_key, payload.as_bytes());
    let expired = json!(format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(payload),
        URL_SAFE_NO_PAD.encode(mac)
    ));
    assert_eq!(
        app.read_cursor(Some(&expired), &binding).unwrap_err().0,
        "cursor expired; start again without a cursor"
    );
    for offset in [-1, 9] {
        let token = json!(app.make_cursor(&binding, offset));
        assert_eq!(
            app.read_cursor(Some(&token), &binding).unwrap_err().0,
            "invalid cursor"
        );
    }
    for malformed in [json!("%.%"), json!("."), json!("x".repeat(513))] {
        assert!(app.read_cursor(Some(&malformed), &binding).is_err());
    }
    assert_eq!(app.page_args(&json!({}), ResultView::Full).unwrap(), 20);
    assert_eq!(app.page_args(&json!({}), ResultView::Compact).unwrap(), 10);
    assert_eq!(
        app.page_args(&json!({"page_size":400}), ResultView::Full)
            .unwrap(),
        100
    );
}

#[test]
fn page_budget_keeps_the_next_offset_and_returns_an_error_for_one_oversize_row() {
    let app = page_app();
    let binding = app.binding("query", &reader("fixture"), &json!(["SELECT 1", 3]));
    let columns = vec!["value".to_string()];
    let cell = "x".repeat(220);
    let page = app.rows_result(
        columns.clone(),
        vec![vec![Cell::Text(cell.clone())]; 3],
        false,
        4,
        Some(3),
        Some(&binding),
        ResultView::Full,
    );
    let body = &page["structuredContent"];
    assert_eq!(body["rows"], json!([{"value":cell}]));
    assert_eq!(body["row_count"], 1);
    assert_eq!(body["offset"], 4);
    assert_eq!(body["page_size"], 3);
    assert_eq!(body["truncated"], true);
    assert_eq!(
        app.read_cursor(body.get("next_cursor"), &binding).unwrap(),
        5
    );

    let last = app.rows_result(
        columns.clone(),
        vec![vec![Cell::Int(7)]],
        true,
        8,
        Some(1),
        Some(&binding),
        ResultView::Structured,
    );
    assert_eq!(
        last["structuredContent"],
        json!({"columns":["value"],"rows":[[7]],"truncated":true})
    );
    let too_big = app.rows_result(
        columns,
        vec![vec![Cell::Text("x".repeat(800))]],
        false,
        0,
        None,
        None,
        ResultView::Compact,
    );
    assert_eq!(too_big["isError"], true);
    assert!(too_big["content"][0]["text"]
        .as_str()
        .unwrap()
        .starts_with("One row exceeds the result budget."));
}
