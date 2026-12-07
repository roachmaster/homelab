//! Exercise the installed gateway constructor and real loopback HTTP handler.
//! Only the selected PostgreSQL query transport is scripted on the branch.
use forge_mcp::db::{
    app::{McpApp, MCP_PATH},
    auth::{generate_token, salted_token_hash},
    boot::assemble_gateway,
    config::load_config,
    http::test_support::{
        oauth::write_private,
        read_queries::Queries,
        wire::{request, transact},
    },
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::DirBuilderExt, path::PathBuf, sync::Arc};
use uuid::Uuid;

const SQL: &str = "SELECT id FROM fixture ORDER BY id";
const FEATURE: &str = include_str!(
    "../../../control-plane/forge-mcp/src/db/features/readonly_sql_and_control_sagas.feature"
);

#[derive(Default)]
struct World {
    root: Option<PathBuf>,
    gateway: Option<Arc<McpApp>>,
    auth: Vec<String>,
    queries: Arc<Queries>,
    replies: Vec<Value>,
    counts: Vec<usize>,
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(path) = self.root.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

impl World {
    fn start(&mut self) -> Result<(), String> {
        self.start_with_policy(None)
    }

    fn start_with_policy(&mut self, access: Option<&Value>) -> Result<(), String> {
        let path = std::env::temp_dir().join(format!("forge-mcp-read-{}", Uuid::new_v4()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| e.to_string())?;
        self.root = Some(path.clone());
        let mut records = Vec::new();
        for name in ["first-reader", "other-reader"] {
            let (id, token) = generate_token();
            let salt = Uuid::new_v4().simple().to_string();
            records.push(json!({"id":id,"name":name,"scopes":["read"],"salt":salt,
                "sha256":salted_token_hash(&salt,&token),"created_at":"2020-01-01T00:00:00Z",
                "expires_at":"2090-01-01T00:00:00Z"}));
            self.auth.push(format!("Bearer {token}"));
        }
        let tokens = path.join("tokens");
        write_private(&tokens, json!({"version":1,"tokens":records}));
        let file = path.join("gateway.json");
        write_private(
            &file,
            json!({"allowed_hosts":["mcp.fixture"],"token_file":tokens}),
        );
        let mut config = load_config(file.to_str().unwrap()).map_err(|e| e.to_string())?;
        if let Some(policy) = access {
            let policy_path = path.join("policy.json");
            write_private(&policy_path, policy.clone());
            config.access = Some(forge_clients::access::AccessVerifier::load(&policy_path)?);
        }
        self.gateway = Some(assemble_gateway(
            Arc::new(config),
            true,
            Some(self.queries.clone()),
            |message| panic!("unexpected gateway diagnostic: {message}"),
        )?);
        Ok(())
    }

    fn call(&mut self, name: &str, mut args: Value, reader: usize) {
        let id = self.replies.len() + 1;
        args["view"] = json!("structured");
        let envelope = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}});
        let req = request(
            "POST",
            MCP_PATH,
            &[
                ("Host", "mcp.fixture"),
                ("Authorization", &self.auth[reader]),
                ("Content-Type", "application/json"),
            ],
            &envelope.to_string(),
        );
        let reply = transact(self.gateway.as_ref().unwrap().clone(), &[req]).remove(0);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["id"], id);
        self.replies.push(reply.body["result"].clone());
        self.counts.push(self.queries.count());
    }
}

fn start(w: &mut World, _: &[String]) -> Result<(), String> {
    w.start()
}

fn refused(value: &Value, reason: &str) -> bool {
    value["isError"] == true
        && value.get("structuredContent").is_none()
        && value["content"][0]["text"]
            .as_str()
            .is_some_and(|msg| msg.contains(reason))
}

#[test]
fn read_only_guards_pagination_and_catalogs_through_the_public_listener() {
    let steps=Steps::<World>::new()
        .given("the read-only SQL gateway can parse and scope incoming queries to granted views and tables",start)
        .when("a caller submits INSERT, UPDATE, DELETE, DDL, COPY, advisory lock, or sleep functions",|w,_|{
            for statement in ["INSERT INTO fixture VALUES (0)","UPDATE fixture SET id=0","DELETE FROM fixture",
                "DROP TABLE fixture","COPY fixture TO STDOUT","SELECT pg_advisory_lock(1)","SELECT pg_sleep(1)"] {
                w.call("query",json!({"sql":statement}),0);
            }
            w.call("query",json!({"sql":SQL,"page_size":1}),0);
            Ok(())
        })
        .then("the gateway rejects the statement before execution and leaves PostgreSQL unchanged",|w,_|ensure(
            w.counts==[0,0,0,0,0,0,0,1] && w.replies[..7].iter().all(|r|refused(r,"")) &&
            w.replies[7]["structuredContent"]["rows"]==json!([[1]]),"a refused statement reached the transport or blocked a subsequent authorized read"))
        .given("the read-only SQL gateway can issue signed or bound continuation cursors for ordered queries",start)
        .when("a caller supplies a cursor from one SQL statement alongside a modified SQL query or page filter",|w,_|{
            w.call("query",json!({"sql":SQL,"page_size":1}),0);
            let cursor=w.replies[0]["structuredContent"]["next_cursor"].as_str().ok_or("first query did not produce a cursor")?.to_owned();
            for (sql,size,reader) in [("SELECT id FROM fixture WHERE id>1 ORDER BY id",1,0),(SQL,2,0),(SQL,1,1),(SQL,1,0)] {
                w.call("query",json!({"sql":sql,"page_size":size,"cursor":cursor}),reader);
            }
            Ok(())
        })
        .then("the gateway refuses the mismatched cursor before running a second query",|w,_|ensure(
            w.counts==[1,1,1,1,2] && w.replies[1..4].iter().all(|r|refused(r,"cursor does not match")) &&
            w.replies[0]["structuredContent"]["rows"]==json!([[1]]) && w.replies[4]["structuredContent"]["rows"]==json!([[2]]) &&
            w.replies[4]["structuredContent"].get("next_cursor").is_none(),"changed query, page size or principal crossed the original cursor boundary"))
        .given("the metadata inspector can filter PostgreSQL catalog results by the database role's grants",start)
        .when("a caller lists tables or describes a table outside the granted read scope",|w,_|{
            for (schema,table) in [("observed","items"),("hidden","notes")] {
                w.call("list_tables",json!({"schema":schema,"page_size":1}),0);
                w.call("describe_table",json!({"schema":schema,"table":table}),0);
            }
            Ok(())
        })
        .then("ungranted objects are omitted or refused without leaking column definitions",|w,_|ensure(
            w.counts==[1,2,3,4] && w.replies[0]["structuredContent"]["rows"]==json!([["observed","items"]]) &&
            w.replies[1]["structuredContent"]["rows"]==json!([["id","integer"]]) &&
            w.replies[2]["structuredContent"]["rows"]==json!([]) && refused(&w.replies[3],"no readable table"),
            "grant-filtered catalog reads did not preserve the expected visible rows and opaque refusal"));
    let report = verify_scenarios(
        FEATURE,
        &steps,
        &[
            "Mutating or administrative SQL statements are rejected before execution",
            "Paginated SQL requires a deterministic query match for cursor continuation",
            "Schema listing and table description hide ungranted schemas",
        ],
    )
    .unwrap();
    assert_eq!(report.scenarios, 3);
}

#[path = "mcp_readonly/connector.rs"]
mod connector;
