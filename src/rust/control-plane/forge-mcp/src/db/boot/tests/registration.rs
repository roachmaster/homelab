//! Boot registry and factory conformance tests for `forge-mcp-db`.

use crate::db::backend::{Cell, QueryOutcome};
use crate::db::boot::memory::{
    MemoryOAuthStore, MemorySeed, MemorySqlClient, MemoryTasks, MemoryTokenStore,
};
use crate::db::boot::{
    memory, register, register_with, BootError, Config, OAuthStoreRequest, OAuthStoreResponse,
    SqlQueryRequest, TokenStoreRequest, TokenStoreResponse, GROUP_ID, PG_SESSION_BINDING,
    TASK_READ_BINDING,
};
use crate::db::task_read::TaskSection;
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("", "/etc/tokens.json");
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new(
        "postgresql://mcp@127.0.0.1:5432/homelab",
        "/nonexistent/forge-mcp-db-tokens.json",
    );
    let group = register(cfg).expect("register succeeds with zero I/O");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), factories) = frozen.into_factories();
    assert!(matches!(
        factories.auth.create(),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(Config::default()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.mcp_db.conflict", &[TASK_READ_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: TASK_READ_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let cfg = Config::default().with_require_pg(true);
    let missing = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing PG binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, binding }
            if group == GROUP_ID && binding == PG_SESSION_BINDING
    ));

    let misordered = Registry::new()
        .register(register(cfg).unwrap())
        .unwrap()
        .register(PreparedGroup::new("forge.postgres", &[PG_SESSION_BINDING], &[], ()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered PG binding fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let task_id = Uuid::new_v4();
    let tasks = MemoryTasks::new();
    tasks.seed(
        task_id,
        TaskSection::Brief,
        QueryOutcome {
            columns: vec!["title".into()],
            rows: vec![vec![Cell::Text("Boot convention".into())]],
            has_more: false,
        },
    );
    let sql = MemorySqlClient::with_rows(vec!["ok".into()], vec![vec![Cell::Int(1)]]);
    let tokens = MemoryTokenStore::new();
    tokens.seed_token("hmcp_test_token", "agent-1", &["read"]);
    let oauth = MemoryOAuthStore::with_client_count(2);

    let frozen = Registry::new()
        .register(register_with(Config::default(), sql, Arc::new(tasks), tokens, oauth).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let reader_prov = Singleton::new(f.task_read.create().unwrap());
    let brief = reader_prov
        .acquire()
        .unwrap()
        .dispatch(&json!({"id": task_id.to_string(), "section": "brief"}))
        .unwrap();
    assert_eq!(brief.rows.len(), 1);

    let sql_prov = Transient::new(f.backend);
    let query = sql_prov
        .acquire()
        .unwrap()
        .execute(SqlQueryRequest {
            sql: "SELECT 1".into(),
            params: vec![],
            limit: 1,
            offset: 0,
            server_side: false,
        })
        .unwrap();
    assert_eq!(query.rows[0][0], Cell::Int(1));

    let auth_prov = Singleton::new(f.auth.create().unwrap());
    let verified = auth_prov
        .acquire()
        .unwrap()
        .execute(TokenStoreRequest::VerifyToken("hmcp_test_token".into()))
        .unwrap();
    assert!(matches!(
        verified,
        TokenStoreResponse::Principal(Some(p)) if p.name == "agent-1"
    ));

    let oauth_prov = Transient::new(f.oauth);
    let count = oauth_prov
        .acquire()
        .unwrap()
        .execute(OAuthStoreRequest::CountClients)
        .unwrap();
    assert_eq!(count, OAuthStoreResponse::ClientCount(2));

    // Also exercise boot::memory::register() group staging.
    let mem_frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem_frozen.group_count(), 1);
}
