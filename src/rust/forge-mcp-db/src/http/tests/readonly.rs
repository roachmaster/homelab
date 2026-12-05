//! Exercise the HTTP read tools and observe the registered query I/O boundary.
use super::{application, authenticated};
use crate::app::{McpApp, MCP_PATH};
use crate::backend::{Cell, Param, QueryOutcome, SqlQueryRequest, ToolError};
use crate::boot::assemble_backend_with;
use crate::http::test_support::wire::{request, transact};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Queries(Mutex<Vec<SqlQueryRequest>>);

impl IoClient for Queries {
    type Request = SqlQueryRequest;
    type Response = QueryOutcome;
    type Error = ToolError;
    fn execute(&self, q: SqlQueryRequest) -> Result<QueryOutcome, ToolError> {
        let out = if q.sql.starts_with("SELECT id FROM fixture") {
            assert!(q.server_side && q.params.is_empty() && q.limit == 1);
            assert!(matches!(q.offset, 0 | 1));
            QueryOutcome {
                columns: vec!["id".into()],
                rows: vec![vec![Cell::Int(1 + q.offset)]],
                has_more: q.offset == 0,
            }
        } else if q.sql.contains("FROM information_schema.tables AS t") {
            assert!(q
                .sql
                .contains("pg_catalog.has_schema_privilege(n.oid, 'USAGE')"));
            assert!(q
                .sql
                .contains("pg_catalog.has_any_column_privilege(c.oid, 'SELECT')"));
            assert!(q.sql.contains("ORDER BY table_schema, table_name"));
            assert!(
                matches!(q.params.as_slice(),[Param::Text(Some(s)), Param::Int(2), Param::Int(0)] if s=="hidden")
            );
            QueryOutcome {
                columns: vec!["table_schema".into(), "table_name".into()],
                rows: vec![],
                has_more: false,
            }
        } else if q.sql.contains("FROM information_schema.columns AS cols") {
            assert!(q
                .sql
                .contains("pg_catalog.has_schema_privilege(n.oid, 'USAGE')"));
            assert!(q.sql.contains(
                "pg_catalog.has_column_privilege(c.oid, cols.ordinal_position::smallint, 'SELECT')"
            ));
            assert!(
                matches!(q.params.as_slice(),[Param::Text(Some(s)), Param::Text(Some(t))] if s=="hidden" && t=="notes")
            );
            QueryOutcome {
                columns: vec![],
                rows: vec![],
                has_more: false,
            }
        } else {
            panic!("unexpected query at read-only boundary");
        };
        self.0.lock().unwrap().push(q);
        Ok(out)
    }
}

fn reader() -> (Arc<McpApp>, Arc<Queries>) {
    let (mut app, _) = application(false, 10);
    let queries = Arc::new(Queries::default());
    Arc::get_mut(&mut app).unwrap().backend = assemble_backend_with(queries.clone()).unwrap();
    (app, queries)
}

fn rpc(app: &Arc<McpApp>, name: &str, mut args: Value) -> Value {
    args["view"] = json!("structured");
    let msg = json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":name,"arguments":args}});
    let reply = transact(
        app.clone(),
        &[request(
            "POST",
            MCP_PATH,
            &authenticated(),
            &msg.to_string(),
        )],
    )
    .remove(0);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["id"], 7);
    reply.body["result"].clone()
}

#[test]
fn query_guard_and_stale_cursors_do_not_reach_the_selected_database_client() {
    let (app, queries) = reader();
    for statement in [
        "INSERT INTO fixture VALUES (0)",
        "UPDATE fixture SET id=0",
        "DELETE FROM fixture",
        "CREATE TABLE fixture2 (id int)",
        "COPY fixture TO STDOUT",
        "SELECT pg_advisory_lock(1)",
        "SELECT pg_sleep(1)",
    ] {
        assert_eq!(
            rpc(&app, "query", json!({"sql":statement}))["isError"],
            true
        );
    }
    assert!(queries.0.lock().unwrap().is_empty());
    let sql = "SELECT id FROM fixture ORDER BY id";
    let first = rpc(&app, "query", json!({"sql":sql,"page_size":1}));
    let cursor = first["structuredContent"]["next_cursor"].as_str().unwrap();
    assert_eq!(first["structuredContent"]["rows"], json!([[1]]));
    for (statement, size) in [
        ("SELECT id FROM fixture WHERE id > 1 ORDER BY id", 1),
        (sql, 2),
    ] {
        let rejected = rpc(
            &app,
            "query",
            json!({"sql":statement,"page_size":size,"cursor":cursor}),
        );
        assert_eq!(rejected["isError"], true);
        assert!(rejected["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("cursor does not match"));
    }
    assert_eq!(queries.0.lock().unwrap().len(), 1);
    let second = rpc(
        &app,
        "query",
        json!({"sql":sql,"page_size":1,"cursor":cursor}),
    );
    assert_eq!(second["structuredContent"]["rows"], json!([[2]]));
    assert!(second["structuredContent"].get("next_cursor").is_none());
    assert_eq!(queries.0.lock().unwrap().len(), 2);
}

#[test]
fn metadata_binds_the_read_grants_and_omits_unreadable_catalog_rows() {
    let (app, queries) = reader();
    let list = rpc(
        &app,
        "list_tables",
        json!({"schema":"hidden","page_size":1}),
    );
    assert_eq!(list["structuredContent"]["rows"], json!([]));
    let describe = rpc(
        &app,
        "describe_table",
        json!({"schema":"hidden","table":"notes"}),
    );
    assert_eq!(describe["isError"], true);
    assert!(describe.get("structuredContent").is_none());
    assert!(describe["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("no readable table"));
    assert_eq!(queries.0.lock().unwrap().len(), 2);
}
