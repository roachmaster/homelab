//! Use the authenticated HTTP adapter, registered Bridge routes and real CRUD task.

use forge_core::{bootstrap::Registry, io_client::IoClient, provider::Factory};
use forge_mcp_db::{
    app::{Authenticator, McpApp},
    auth::{FailureLimiter, Principal},
    backend::Backend,
    config::load_config,
    http::handle_connection,
};
use forge_postgres::{
    boot::{register_crud_with, CrudConfig, CrudGrant, CrudParameter, CrudQuery},
    task::{CrudError, CrudOperation, CrudRow},
};
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex},
    time::Duration,
};
use uuid::Uuid;

const SUBJECT: &str = "static:bbbbbbbbbbbb";
const ID: &str = "00000000-0000-0000-0000-000000000023";
const DSN: &str = "host=/unselected-forge-fixture dbname=fixture user=fixture";

struct Auth;

impl Authenticator for Auth {
    fn authenticate(&self, headers: &[(String, String)]) -> Option<Principal> {
        let token = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))?;
        (token.1 == "Bearer spruce-fixture").then(|| Principal {
            token_id: "bbbbbbbbbbbb".into(),
            name: "Scenario principal".into(),
            scopes: ["read".into()].into(),
            subject: Some(SUBJECT.into()),
        })
    }

    fn error(&self) -> Option<String> {
        None
    }
}

#[derive(Default)]
struct Sql {
    expected: Mutex<Vec<&'static str>>,
    observed: Mutex<Vec<&'static str>>,
}

struct SqlClient(Arc<Sql>);

impl IoClient for SqlClient {
    type Request = CrudQuery;
    type Response = Vec<CrudRow>;
    type Error = CrudError;

    fn execute(&self, query: CrudQuery) -> Result<Vec<CrudRow>, CrudError> {
        let matched = {
            let mut expected = self.0.expected.lock().unwrap();
            assert!(!expected.is_empty(), "unexpected PostgreSQL I/O");
            expected.remove(0)
        };
        assert_eq!(query.owner(), "alice");
        assert!(query.sql().contains("agent_labels"));
        assert!(query
            .params()
            .contains(&CrudParameter::Id(ID.parse().unwrap())));
        match matched {
            "create" => assert!(query.sql().starts_with("INSERT")),
            "update" => {
                assert!(query.sql().starts_with("UPDATE"));
                assert!(query.params().contains(&CrudParameter::Number(1)));
            }
            "delete" => assert!(query.sql().contains("\"deleted_at\" = CURRENT_TIMESTAMP")),
            _ => unreachable!(),
        }
        self.0.observed.lock().unwrap().push(matched);
        Ok(vec![CrudRow {
            id: ID.parse().unwrap(),
            revision: 2,
            fields: [("label".into(), "updated".into())].into(),
        }])
    }
}

struct Reply {
    status: u16,
    headers: String,
    body: Value,
}

#[derive(Default)]
struct World {
    sql: Arc<Sql>,
    app: Option<Arc<McpApp>>,
    replies: Vec<Reply>,
}

impl World {
    fn prepare(&mut self, granted: bool) {
        let subject = if granted {
            SUBJECT
        } else {
            "static:aaaaaaaaaaaa"
        };
        let path = std::env::temp_dir().join(format!("forge-mcp-bridge-{}.json", Uuid::new_v4()));
        std::fs::write(
            &path,
            json!({
                "allowed_hosts": ["mcp.fixture"],
                "postgres_admin": {"dsn": DSN, "row_crud": {"profile": "agent_store", "grants": [{
                    "subject": subject, "owner": "alice", "resource": "agent_labels",
                    "operations": ["create", "update", "delete"]
                }]}}
            })
            .to_string(),
        )
        .unwrap();
        let config = load_config(path.to_str().unwrap());
        std::fs::remove_file(path).unwrap();
        let frozen = Registry::new()
            .register(register_crud_with(
                CrudConfig::new(
                    "agent_store",
                    DSN.parse().unwrap(),
                    None,
                    vec![CrudGrant {
                        subject: subject.into(),
                        owner: "alice".into(),
                        resource: "agent_labels".into(),
                        operations: [
                            CrudOperation::Create,
                            CrudOperation::Update,
                            CrudOperation::Delete,
                        ]
                        .into(),
                    }],
                )
                .unwrap(),
                SqlClient(self.sql.clone()),
            ))
            .unwrap()
            .freeze()
            .unwrap();
        let task = frozen.into_factories().1.create().unwrap();
        self.app = Some(Arc::new(
            McpApp::new(
                Arc::new(config.unwrap()),
                Arc::new(Auth),
                Backend::new(DSN.into(), 100),
                Arc::new(FailureLimiter::new(5, 60, 60, 60)),
            )
            .with_postgres_rows(task),
        ));
    }

    fn send(&mut self, method: &str, op: &str, payload: Value) {
        let app = self.app.as_ref().unwrap().clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        let worker = std::thread::spawn(move || handle_connection(server, app));
        let body = json!({"payload": payload}).to_string();
        write!(client, "{method} /forge/v1/dispatch HTTP/1.1\r\nHost: mcp.fixture\r\nAuthorization: Bearer spruce-fixture\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: postgres.crud.{op}\r\nForge-Request-Id: request-{op}\r\nForge-Correlation-Id: saga-parent\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        client.shutdown(Shutdown::Write).unwrap();
        let mut reply = String::new();
        client.read_to_string(&mut reply).unwrap();
        worker.join().unwrap();
        let (headers, body) = reply.split_once("\r\n\r\n").unwrap();
        self.replies.push(Reply {
            status: headers.split_whitespace().nth(1).unwrap().parse().unwrap(),
            headers: headers.into(),
            body: serde_json::from_str(body).unwrap(),
        });
    }

    fn writes(&mut self) {
        self.sql
            .expected
            .lock()
            .unwrap()
            .extend(["create", "update", "delete"]);
        self.send(
            "POST",
            "create",
            json!({"resource":"agent_labels","id":ID,"fields":{"label":"updated"}}),
        );
        self.send("PATCH", "update", json!({"resource":"agent_labels","id":ID,"expected_revision":1,"fields":{"label":"updated"}}));
        self.send(
            "DELETE",
            "delete",
            json!({"resource":"agent_labels","id":ID}),
        );
    }
}

#[test]
fn authenticated_mcp_bridge_correlates_one_typed_write_and_denies_ungranted_writes() {
    let steps = Steps::<World>::new()
        .given("Forge MCP can translate an authenticated REST request into a typed command", |w, _| {
            w.prepare(true);
            Ok(())
        })
        .given("the caller can perform the operation under the role assigned by Forge", |w, _| {
            ensure(w.app.is_some(), "configured writer was not constructed")
        })
        .given("Forge Bridge can evaluate the verified principal against the requested operation", |w, _| {
            w.prepare(false);
            Ok(())
        })
        .when("the caller sends POST, PATCH, or DELETE for an admitted resource", |w, _| {
            w.writes();
            Ok(())
        })
        .when("an authenticated caller requests a write beyond its granted role", |w, _| {
            w.send("DELETE", "delete", json!({"resource":"agent_labels","id":ID}));
            Ok(())
        })
        .then("Forge records one Bridge dispatch carrying the corresponding create, update, or delete payload", |w, _| {
            ensure(
                *w.sql.observed.lock().unwrap() == ["create", "update", "delete"]
                    && w.sql.expected.lock().unwrap().is_empty(),
                "an HTTP write did not reach exactly one matching owner-scoped database request",
            )
        })
        .then("the client receives the correlated outcome for its request", |w, _| {
            ensure(
                w.replies.iter().map(|r| r.status).eq([201, 200, 200])
                    && w.replies[0].body["row"]["id"] == ID
                    && w.replies[1].body["row"]["revision"] == 2
                    && w.replies[2].body["deleted"] == true
                    && w.replies.iter().zip(["create", "update", "delete"]).all(|(r, op)|
                        r.headers.lines().any(|line| line == format!("Forge-Request-Id: request-{op}"))
                            && r.headers.lines().any(|line| line == "Forge-Correlation-Id: saga-parent")),
                "the REST responses lost the operation result or its validated identity",
            )
        })
        .then("the client receives a forbidden result before any database command begins", |w, _| {
            ensure(
                w.replies.len() == 1 && w.replies[0].status == 403
                    && w.sql.observed.lock().unwrap().is_empty(),
                "a forbidden request reached PostgreSQL or returned the wrong status",
            )
        });
    let feature = include_str!("../features/forge_edge_mcp_bridge.feature");
    assert_eq!(verify(feature, &steps).unwrap().scenarios, 2);
}

#[test]
fn bridge_selects_one_scoped_manager_operation_and_rejects_unknown_routes() {
    let steps = Steps::<World>::new()
        .given(
            "Forge Bridge can select a registered operation from typed command metadata",
            |w, _| {
                w.prepare(true);
                Ok(())
            },
        )
        .given(
            "the caller can perform that operation under its assigned role",
            |w, _| {
                w.sql.expected.lock().unwrap().push("delete");
                Ok(())
            },
        )
        .given(
            "Forge Bridge can enforce the registered operation and role requirements",
            |w, _| {
                w.prepare(false);
                Ok(())
            },
        )
        .when(
            "a portal or MCP database command passes admission",
            |w, _| {
                w.send(
                    "DELETE",
                    "delete",
                    json!({"resource":"agent_labels","id":ID}),
                );
                Ok(())
            },
        )
        .when(
            "a request claims an ungranted role or names an unsupported operation",
            |w, _| {
                w.send(
                    "DELETE",
                    "delete",
                    json!({"resource":"agent_labels","id":ID}),
                );
                w.send(
                    "DELETE",
                    "truncate",
                    json!({"resource":"agent_labels","id":ID}),
                );
                Ok(())
            },
        )
        .then(
            "the manager receives exactly one admitted operation for the declared resource",
            |w, _| {
                ensure(
                    *w.sql.observed.lock().unwrap() == ["delete"]
                        && w.sql.expected.lock().unwrap().is_empty(),
                    "the registered resource did not receive one deletion",
                )
            },
        )
        .then(
            "the request result identifies the operation that ran",
            |w, _| {
                ensure(
                    w.replies.len() == 1
                        && w.replies[0].status == 200
                        && w.replies[0].body == json!({"deleted":true,"id":ID})
                        && w.replies[0]
                            .headers
                            .contains("Forge-Request-Id: request-delete"),
                    "the manager result did not identify the admitted deletion",
                )
            },
        )
        .then(
            "Forge rejects the request before the manager receives it",
            |w, _| {
                ensure(
                    w.replies.iter().map(|r| r.status).eq([403, 404])
                        && w.sql.observed.lock().unwrap().is_empty(),
                    "an ungranted or unknown operation reached SQL",
                )
            },
        );
    let feature = include_str!("../features/forge_edge_bridge_postgres_manager.feature");
    assert_eq!(verify(feature, &steps).unwrap().scenarios, 2);
}
