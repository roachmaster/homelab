//! Protected PostgreSQL 16 proof for the installed MCP manager's transaction boundary.
use forge_mcp::db::{
    app::McpApp,
    auth::{generate_token, salted_token_hash},
    boot::assemble_gateway,
    config::load_config,
    http::test_support::{
        oauth::write_private,
        wire::{request, transact, Reply},
    },
};
use forge_postgres::pg_fixture::{pg16_available, DisposablePostgresCluster};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use serde_json::{json, Value};
use std::sync::Arc;

struct Manager {
    cluster: DisposablePostgresCluster,
    gateway: Arc<McpApp>,
    admin: String,
    reader: String,
}

impl Manager {
    fn start() -> Result<Self, String> {
        let cluster = DisposablePostgresCluster::start()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(cluster.admin_exec(&[
            "CREATE ROLE edge_manager LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOINHERIT NOREPLICATION",
            "GRANT CONNECT ON DATABASE forge_agent TO edge_manager",
            "CREATE SCHEMA edge_notes AUTHORIZATION edge_manager",
            "SET ROLE edge_manager",
            "CREATE TABLE edge_notes.items (id bigint PRIMARY KEY, label text NOT NULL)",
            "CREATE TABLE edge_notes.references_to_items (item_id bigint PRIMARY KEY REFERENCES edge_notes.items(id) ON DELETE NO ACTION DEFERRABLE INITIALLY DEFERRED)",
            "INSERT INTO edge_notes.items VALUES (41,'free'),(42,'referenced')",
            "INSERT INTO edge_notes.references_to_items VALUES(42)",
        ],false))?;
        let (admin_id, admin) = generate_token();
        let (reader_id, reader) = generate_token();
        let tokens = cluster.root.join("manager-edge-tokens.json");
        let record = |id: &str, token: &str| {
            let salt = forge_mcp::db::util::token_hex(16);
            json!({"id":id,"name":"manager-edge","scopes":["read"],"salt":salt,
                "sha256":salted_token_hash(&salt,token),"created_at":"2025-01-01T00:00:00Z",
                "expires_at":"2099-01-01T00:00:00Z","revoked_at":null})
        };
        write_private(
            &tokens,
            json!({"version":1,"tokens":[record(&admin_id,&admin),record(&reader_id,&reader)]}),
        );
        let config = cluster.root.join("manager-edge.json");
        write_private(
            &config,
            json!({"allowed_hosts":["mcp.fixture"],"token_file":tokens,
            "postgres_admin":{"dsn":format!("host={} dbname=forge_agent user=edge_manager",cluster.root.display()),
              "grants":[{"subject":format!("static:{admin_id}"),"target":{"schema":"edge_notes","table":"items"},
                         "destinations":["postgres.row.delete"]}]}}),
        );
        let gateway = assemble_gateway(
            Arc::new(load_config(config.to_str().unwrap()).map_err(|e| e.to_string())?),
            true,
            None,
            |err| panic!("unexpected startup diagnostic: {err}"),
        )?;
        Ok(Self {
            cluster,
            gateway,
            admin,
            reader,
        })
    }
    fn rows(&self) -> Result<Value, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let admin=self.cluster.connect("postgres").await?;
            let result=admin.query_one("SELECT jsonb_build_object('items',(SELECT jsonb_agg(id ORDER BY id) FROM edge_notes.items),'references',(SELECT jsonb_agg(item_id ORDER BY item_id) FROM edge_notes.references_to_items))",&[]).await.map_err(|e|e.to_string())?;
            Ok(result.get(0))
        })
    }
    fn delete(&self, id: i64, bearer: &str) -> Reply {
        let auth = format!("Bearer {bearer}");
        let body =
            json!({"payload":{"target":{"schema":"edge_notes","table":"items"},"key":{"id":id}}});
        let headers = [
            ("Host", "mcp.fixture"),
            ("Content-Type", "application/json"),
            ("Authorization", auth.as_str()),
            ("Forge-Envelope-Version", "1"),
            ("Forge-Contract-Version", "1"),
            ("Forge-Destination", "postgres.row.delete"),
            ("Forge-Request-Id", "manager-edge"),
        ];
        transact(
            self.gateway.clone(),
            &[request(
                "POST",
                "/forge/v1/dispatch",
                &headers,
                &body.to_string(),
            )],
        )
        .remove(0)
    }
}

#[derive(Default)]
struct World {
    manager: Option<Manager>,
    reply: Option<Reply>,
    before: Value,
}
fn start(w: &mut World, _: &[String]) -> Result<(), String> {
    let manager = Manager::start()?;
    w.before = manager.rows()?;
    ensure(
        w.before == json!({"items":[41,42],"references":[42]}),
        "missing private fixture data",
    )?;
    let denied = manager.delete(41, &manager.reader);
    ensure(
        denied.status == 403 && manager.rows()? == w.before,
        "a read grant admitted a database mutation",
    )?;
    w.manager = Some(manager);
    Ok(())
}

#[test]
fn authenticated_manager_commits_only_the_permitted_row_and_reports_a_deferred_commit_failure() {
    if !pg16_available() {
        eprintln!("protected PostgreSQL manager edge did not execute");
        return;
    }
    let steps=Steps::<World>::new()
        .given("the manager can execute bounded schema or row operations with its assigned database role",start)
        .when("an admitted operation succeeds inside the permitted database scope",|w,_|{
            let m=w.manager.as_ref().unwrap();w.reply=Some(m.delete(41,&m.admin));Ok(())
        })
        .then("PostgreSQL commits the change and the operation result identifies the affected resource",|w,_|{
            let m=w.manager.as_ref().unwrap();let r=w.reply.as_ref().unwrap();
            ensure(r.status==200 && r.body==json!({"deleted":true,"key":{"id":"41"}})
                && m.rows()?==json!({"items":[42],"references":[42]}),"manager response or independently read commit differs")
        })
        .given("the manager can execute an operation as one PostgreSQL transaction",start)
        .when("PostgreSQL denies the operation or a statement fails after the transaction starts",|w,_|{
            let m=w.manager.as_ref().unwrap();w.reply=Some(m.delete(42,&m.admin));Ok(())
        })
        .then("PostgreSQL rolls back the transaction and Forge reports the failure",|w,_|{
            let m=w.manager.as_ref().unwrap();let r=w.reply.as_ref().unwrap();
            ensure(r.status==409 && r.body==json!({"error":"PostgreSQL operation conflicts with database state"})
                && m.rows()?==w.before,"deferred failure returned approval or left a partial commit")?;
            let next=m.delete(41,&m.admin);
            ensure(next.status==200 && m.rows()?==json!({"items":[42],"references":[42]}),
                "manager did not recover after the failed commit")
        });
    assert_eq!(
        verify_scenarios(
            include_str!(
                "../../../../../authoring/forge-scene/features/forge_edge_postgres_manager_database.feature"
            ),
            &steps,
            &[
                "An admitted operation commits within its database scope",
                "A failed database operation rolls back"
            ]
        )
        .unwrap()
        .scenarios,
        2
    );
}
