//! Exercise the HTTP read tools and observe the registered query I/O boundary.
use super::transport::{application, authenticated};
use crate::db::app::{McpApp, MCP_PATH};
use crate::db::boot::assemble_backend_with;
use crate::db::http::test_support::read_queries::Queries;
use crate::db::http::test_support::wire::{request, transact};
use serde_json::{json, Value};
use std::sync::Arc;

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
    assert!(queries.count() == 0);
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
    assert_eq!(queries.count(), 1);
    let second = rpc(
        &app,
        "query",
        json!({"sql":sql,"page_size":1,"cursor":cursor}),
    );
    assert_eq!(second["structuredContent"]["rows"], json!([[2]]));
    assert!(second["structuredContent"].get("next_cursor").is_none());
    assert_eq!(queries.count(), 2);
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
    assert_eq!(queries.count(), 2);
}
