//! Authenticated HTTP behavior through the shared gateway and real CRUD task.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use forge_postgres::boot::{register_crud_with, CrudConfig, CrudGrant, CrudParameter, CrudQuery};
use forge_postgres::task::{CrudError, CrudOperation, CrudRow};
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
const DSN: &str = "host=/unavailable dbname=forge_agent user=fixture";
const ID: &str = "00000000-0000-0000-0000-000000000023";

#[derive(Default)]
struct Database {
    requests: Mutex<Vec<CrudQuery>>,
    replies: Mutex<VecDeque<Vec<CrudRow>>>,
}
struct Script(Arc<Database>);

impl IoClient for Script {
    type Request = CrudQuery;
    type Response = Vec<CrudRow>;
    type Error = CrudError;

    fn execute(&self, query: CrudQuery) -> Result<Vec<CrudRow>, CrudError> {
        self.0.requests.lock().unwrap().push(query);
        Ok(self
            .0
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected database call"))
    }
}

fn application_with_crud(database: Arc<Database>) -> Arc<McpApp> {
    let raw = json!({
        "allowed_hosts": [HOST],
        "postgres_admin": {
            "dsn": DSN,
            "row_crud": {
                "profile": "agent_store",
                "grants": [{
                    "subject": SUBJECT, "owner": "alice", "resource": "agent_labels",
                    "operations": ["create", "read", "update", "delete"]
                }]
            }
        }
    });
    let path = std::env::temp_dir().join(format!(
        "forge-http-crud-{}.json",
        crate::db::util::token_hex(16)
    ));
    std::fs::write(&path, raw.to_string()).unwrap();
    let parsed = load_config(path.to_str().unwrap());
    std::fs::remove_file(path).unwrap();
    let config = CrudConfig::new(
        "agent_store",
        DSN.parse().unwrap(),
        None,
        vec![CrudGrant {
            subject: SUBJECT.into(),
            owner: "alice".into(),
            resource: "agent_labels".into(),
            operations: [
                CrudOperation::Create,
                CrudOperation::Read,
                CrudOperation::Update,
                CrudOperation::Delete,
            ]
            .into(),
        }],
    )
    .unwrap();
    let frozen = Registry::new()
        .register(register_crud_with(config, Script(database)))
        .unwrap()
        .freeze()
        .unwrap();
    let task = frozen.into_factories().1.create().unwrap();
    Arc::new(
        McpApp::new(
            Arc::new(parsed.unwrap()),
            Arc::new(AuthFixture::default()),
            Backend::new(DSN.into(), 100),
            Arc::new(FailureLimiter::new(10, 60, 90, 120)),
        )
        .with_postgres_rows(task),
    )
}

fn gateway(method: &str, path: &str, destination: &str, payload: Option<Value>) -> String {
    let mut headers = authenticated().to_vec();
    headers.extend([
        ("Forge-Envelope-Version", "1"),
        ("Forge-Contract-Version", "1"),
        ("Forge-Destination", destination),
        ("Forge-Request-Id", "crud-fixture"),
        ("Forge-Correlation-Id", "crud-parent"),
    ]);
    request(
        method,
        path,
        &headers,
        &payload
            .map(|data| json!({"payload": data}).to_string())
            .unwrap_or_default(),
    )
}

#[test]
fn all_four_http_methods_use_the_configured_task_and_owner_scope() {
    let db = Arc::new(Database::default());
    let row = |revision, label: &str| CrudRow {
        id: ID.parse().unwrap(),
        revision,
        fields: [("label".into(), label.into())].into(),
    };
    db.replies.lock().unwrap().extend([
        vec![row(1, "first")],
        vec![row(1, "first")],
        vec![row(2, "updated")],
        vec![row(3, "updated")],
    ]);
    let app = application_with_crud(db.clone());
    let path = dispatch_wire::PATH;
    let replies = transact(
        app,
        &[
            gateway(
                "POST",
                path,
                "postgres.crud.create",
                Some(json!({"resource":"agent_labels","id":ID,"fields":{"label":"first"}})),
            ),
            gateway(
                "GET",
                &format!("{path}?resource=agent_labels&id={ID}"),
                "postgres.crud.read",
                None,
            ),
            gateway(
                "PATCH",
                path,
                "postgres.crud.update",
                Some(
                    json!({"resource":"agent_labels","id":ID,"expected_revision":1,"fields":{"label":"updated"}}),
                ),
            ),
            gateway(
                "DELETE",
                path,
                "postgres.crud.delete",
                Some(json!({"resource":"agent_labels","id":ID})),
            ),
        ],
    );
    assert_eq!(
        replies.iter().map(|reply| reply.status).collect::<Vec<_>>(),
        [201, 200, 200, 200]
    );
    assert!(replies.iter().all(|reply| {
        reply
            .head
            .lines()
            .any(|line| line == "Forge-Request-Id: crud-fixture")
            && reply
                .head
                .lines()
                .any(|line| line == "Forge-Correlation-Id: crud-parent")
    }));
    assert_eq!(replies[0].body["row"]["id"], ID);
    assert_eq!(replies[1].body["rows"][0]["fields"]["label"], "first");
    assert_eq!(replies[2].body["row"]["revision"], 2);
    assert_eq!(replies[3].body, json!({"deleted":true,"id":ID}));
    let requests = db.requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert!(requests.iter().all(|query| query.owner() == "alice"));
    assert!(requests[1].read_only());
    assert!(requests[2].sql().contains("\"revision\" = $3"));
    assert_eq!(requests[2].params()[2], CrudParameter::Number(1));
    assert!(requests[3]
        .sql()
        .contains("\"deleted_at\" = CURRENT_TIMESTAMP"));
}

#[test]
fn mismatches_bad_metadata_and_ungranted_resources_make_no_database_calls() {
    let db = Arc::new(Database::default());
    let app = application_with_crud(db.clone());
    let path = dispatch_wire::PATH;
    let wrong_method = gateway(
        "POST",
        path,
        "postgres.crud.delete",
        Some(json!({"resource":"agent_labels","id":ID})),
    );
    let bad_query = gateway(
        "GET",
        &format!("{path}?resource=agent_labels&resource=coding_tasks"),
        "postgres.crud.read",
        None,
    );
    let invalid_owner = gateway(
        "PATCH",
        path,
        "postgres.crud.update",
        Some(
            json!({"resource":"agent_labels","id":ID,"expected_revision":1,"fields":{"owner_id":"bob"}}),
        ),
    );
    let ungranted = gateway(
        "DELETE",
        path,
        "postgres.crud.delete",
        Some(json!({"resource":"coding_tasks","id":ID})),
    );
    let anonymous = request(
        "GET",
        &format!("{path}?resource=agent_labels"),
        &[("Host", HOST)],
        "",
    );
    let replies = transact(
        app,
        &[wrong_method, bad_query, invalid_owner, ungranted, anonymous],
    );
    assert_eq!(
        replies.iter().map(|reply| reply.status).collect::<Vec<_>>(),
        [405, 400, 400, 403, 401]
    );
    assert!(replies[3].head.contains("Forge-Request-Id: crud-fixture"));
    assert!(!replies[0].head.contains("Forge-Request-Id"));
    assert!(db.requests.lock().unwrap().is_empty());
}
