//! Existing authenticated administration routes now use the public PostgreSQL task.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use forge_postgres::boot::{register_admin_with, AdminConfig, AdminGrant, AdminQuery};
use forge_postgres::task::{AdminError, AdminOperation, AdminOutcome, AdminTarget};
use serde_json::{json, Value};

use super::transport::{authenticated, AuthFixture};
use crate::db::app::McpApp;
use crate::db::auth::FailureLimiter;
use crate::db::backend::Backend;
use crate::db::config::load_config;
use crate::db::dispatch_wire;
use crate::db::http::test_support::oauth::HOST;
use crate::db::http::test_support::wire::{request, transact};

const SUBJECT: &str = "static:bbbbbbbbbbbb";
const DSN: &str = "host=/unused-admin-socket dbname=forge_agent user=fixture";

struct Script {
    statements: Arc<Mutex<Vec<String>>>,
    replies: Mutex<VecDeque<AdminOutcome>>,
}

impl IoClient for Script {
    type Request = AdminQuery;
    type Response = AdminOutcome;
    type Error = AdminError;

    fn execute(&self, query: AdminQuery) -> Result<AdminOutcome, AdminError> {
        self.statements
            .lock()
            .unwrap()
            .push(query.statement().into());
        Ok(self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected admin call"))
    }
}

fn admin_request(destination: &str, payload: Value) -> String {
    let mut headers = authenticated().to_vec();
    headers.extend([
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", destination),
        ("Forge-Request-Id", "admin-fixture"),
    ]);
    request(
        "POST",
        dispatch_wire::PATH,
        &headers,
        &json!({"payload": payload}).to_string(),
    )
}

#[test]
fn schema_and_exact_key_routes_use_the_injected_task_and_preserve_responses() {
    let raw = json!({
        "allowed_hosts": [HOST],
        "postgres_admin": {
            "dsn": DSN,
            "grants": [{
                "subject": SUBJECT,
                "target": {"schema": "app", "table": "notes"},
                "destinations": ["postgres.table.create", "postgres.column.add", "postgres.row.delete"]
            }]
        }
    });
    let path = std::env::temp_dir().join(format!(
        "forge-http-admin-{}.json",
        crate::db::util::token_hex(16)
    ));
    std::fs::write(&path, raw.to_string()).unwrap();
    let config = load_config(path.to_str().unwrap());
    std::fs::remove_file(path).unwrap();
    let statements = Arc::new(Mutex::new(Vec::new()));
    let script = Script {
        statements: statements.clone(),
        replies: Mutex::new(VecDeque::from([
            AdminOutcome::TableCreated,
            AdminOutcome::ColumnAdded,
            AdminOutcome::RowDeleted(Some([("id".into(), "42".into())].into())),
            AdminOutcome::RowDeleted(None),
        ])),
    };
    let typed = AdminConfig::new(
        DSN.parse().unwrap(),
        None,
        vec![AdminGrant {
            subject: SUBJECT.into(),
            target: AdminTarget {
                schema: "app".into(),
                table: "notes".into(),
            },
            operations: [
                AdminOperation::CreateTable,
                AdminOperation::AddColumn,
                AdminOperation::DeleteRow,
            ]
            .into(),
        }],
    )
    .unwrap();
    let task = Registry::new()
        .register(register_admin_with(typed, script))
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories()
        .1
        .create()
        .unwrap();
    let app = Arc::new(
        McpApp::new(
            Arc::new(config.unwrap()),
            Arc::new(AuthFixture::default()),
            Backend::new(DSN.into(), 100),
            Arc::new(FailureLimiter::new(10, 60, 90, 120)),
        )
        .with_postgres_admin(task),
    );

    let target = json!({"schema":"app", "table":"notes"});
    let requests = [
        admin_request(
            "postgres.table.create",
            json!({"target":target, "columns":[{"name":"id","type":"bigint","identity":true}],"primary_key":["id"]}),
        ),
        admin_request(
            "postgres.column.add",
            json!({"target":target, "column":{"name":"label","type":"text"}}),
        ),
        admin_request(
            "postgres.row.delete",
            json!({"target":target,"key":{"id":42}}),
        ),
        admin_request(
            "postgres.row.delete",
            json!({"target":target,"key":{"id":42}}),
        ),
        admin_request(
            "postgres.row.delete",
            json!({"target":{"schema":"app","table":"other"},"key":{"id":42}}),
        ),
        admin_request(
            "postgres.column.add",
            json!({"target":target,"column":{"name":"invalid-field","type":"text"}}),
        ),
    ];
    let replies = transact(app, &requests);
    assert_eq!(
        replies.iter().map(|reply| reply.status).collect::<Vec<_>>(),
        [201, 200, 200, 200, 403, 400]
    );
    assert_eq!(replies[0].body, json!({"created":true}));
    assert_eq!(replies[1].body, json!({"added":true}));
    assert_eq!(replies[2].body, json!({"deleted":true,"key":{"id":"42"}}));
    assert_eq!(replies[3].body, json!({"deleted":false,"key":null}));
    assert_eq!(*statements.lock().unwrap(), [
        "CREATE TABLE \"app\".\"notes\" (\"id\" bigint GENERATED BY DEFAULT AS IDENTITY, PRIMARY KEY (\"id\"))",
        "ALTER TABLE ONLY \"app\".\"notes\" ADD COLUMN \"label\" text",
        "LOCK TABLE ONLY \"app\".\"notes\" IN ROW EXCLUSIVE MODE",
        "LOCK TABLE ONLY \"app\".\"notes\" IN ROW EXCLUSIVE MODE",
    ]);
}
