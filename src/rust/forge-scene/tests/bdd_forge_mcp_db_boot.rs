use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_mcp::db::backend::{Cell, QueryOutcome};
use forge_mcp::db::boot::memory::{
    MemoryOAuthStore, MemorySqlClient, MemoryTasks, MemoryTokenStore,
};
use forge_mcp::db::boot::{
    register, register_with, BootError, Config, OAuthStoreRequest, OAuthStoreResponse,
    SqlQueryRequest, TokenStoreRequest, TokenStoreResponse,
};
use forge_mcp::db::task_read::TaskSection;
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

const FEATURE: &str = include_str!("../features/forge_mcp_db_boot.feature");

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    all_ok: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the MCP DB boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the MCP DB boot module can bind in-memory backend, task, auth, and OAuth doubles",
            |_, _| Ok(()),
        )
        .when(
            "MCP DB is staged with a nonexistent token file path",
            |w, _| {
                let cfg = Config::new(
                    "postgresql://mcp@127.0.0.1:5432/homelab",
                    "/nonexistent/mcp-db-bdd-tokens.json",
                );
                let group = register(cfg).map_err(|e| e.to_string())?;
                w.register_ok = true;
                let frozen = Registry::new()
                    .register(group)
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                w.construction_failed = matches!(f.auth.create(), Err(BootError::Construction(_)));
                Ok(())
            },
        )
        .when(
            "MCP DB is registered with memory doubles and all four providers execute",
            |w, _| {
                let id = Uuid::new_v4();
                let tasks = MemoryTasks::new();
                tasks.seed(
                    id,
                    TaskSection::Brief,
                    QueryOutcome {
                        columns: vec!["title".into()],
                        rows: vec![vec![Cell::Text("Brief".into())]],
                        has_more: false,
                    },
                );
                let sql = MemorySqlClient::with_rows(vec!["n".into()], vec![vec![Cell::Int(7)]]);
                let auth = MemoryTokenStore::new();
                auth.seed_token("tok-1", "codex", &["read"]);
                let oauth = MemoryOAuthStore::with_client_count(3);

                let frozen = Registry::new()
                    .register(
                        register_with(Config::default(), sql, Arc::new(tasks), auth, oauth)
                            .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let tr = Singleton::new(f.task_read.create().map_err(|e| e.to_string())?);
                let q1 = tr
                    .acquire()
                    .unwrap()
                    .dispatch(&json!({"id": id.to_string(), "section": "brief"}))
                    .map_err(|e| e.to_string())?;
                let sql_p = Transient::new(f.backend);
                let q2 = sql_p
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(SqlQueryRequest {
                        sql: "SELECT 7".into(),
                        params: vec![],
                        limit: 1,
                        offset: 0,
                        server_side: false,
                    })
                    .map_err(|e| e.to_string())?;
                let auth_p = Singleton::new(f.auth.create().map_err(|e| e.to_string())?);
                let q3 = auth_p
                    .acquire()
                    .unwrap()
                    .execute(TokenStoreRequest::VerifyToken("tok-1".into()))
                    .map_err(|e| e.to_string())?;
                let oauth_p = Transient::new(f.oauth);
                let q4 = oauth_p
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(OAuthStoreRequest::CountClients)
                    .map_err(|e| e.to_string())?;
                w.all_ok = q1.rows.len() == 1
                    && q2.rows[0][0] == Cell::Int(7)
                    && matches!(q3, TokenStoreResponse::Principal(Some(_)))
                    && q4 == OAuthStoreResponse::ClientCount(3);
                Ok(())
            },
        )
        .then(
            "staging succeeds while auth factory creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then(
            "every provider returns its seeded in-memory response",
            |w, _| ensure(w.all_ok, "one or more MCP DB doubles failed"),
        )
}

#[test]
fn forge_mcp_db_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_mcp_db_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
