//! Exercises HTTP admission and result handling over the real proxy and a scripted database.

use super::*;
use crate::proxy::{register_proxy_with, ProxyCommand, ProxyQuery, ProxyRows};
use forge_core::{
    bootstrap::Registry,
    io_client::IoClient,
    provider::{Factory, InstanceProvider, Singleton},
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

struct ScriptedDatabase {
    replies: Mutex<VecDeque<Result<Vec<Value>, ProxyError>>>,
    calls: Arc<Mutex<Vec<ProxyQuery>>>,
}

impl IoClient for ScriptedDatabase {
    type Request = ProxyQuery;
    type Response = ProxyRows;
    type Error = ProxyError;

    fn execute(&self, query: ProxyQuery) -> Result<ProxyRows, ProxyError> {
        self.calls.lock().unwrap().push(query);
        let response = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected query")?;
        let mut rows = ProxyRows::default();
        for row in response {
            rows.push(row)?;
        }
        Ok(rows)
    }
}

fn build_proxy(
    fixture: &ConfigFixture,
    script: impl IntoIterator<Item = Result<Vec<Value>, ProxyError>>,
) -> (Singleton<Proxy>, Arc<Mutex<Vec<ProxyQuery>>>) {
    let mut config = fixture.config();
    // A single-token fixture file cannot be loaded as a PostgreSQL passfile.
    config.password_file = Some(config.callers[0].1.clone());
    let calls = Arc::default();
    let database = ScriptedDatabase {
        replies: Mutex::new(script.into_iter().collect()),
        calls: Arc::clone(&calls),
    };
    let (_, factory) = Registry::new()
        .register(register_proxy_with(config, database))
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    (Singleton::new(factory.create().unwrap()), calls)
}

fn operation(proxy: &Proxy, token_index: u32, name: &str, args: Value) -> (u16, Value) {
    call(
        proxy,
        &Notifications::new(),
        "/v1/operation",
        &format!("{token_index:064x}"),
        "application/json",
        &json!({"operation":name, "args":args}).to_string(),
    )
}

const TASKS: &str = "read.forge_agent.coding_tasks";

#[test]
fn http_read_binds_owner_scope_and_returns_the_database_rows() {
    let fixture = ConfigFixture::new("/owned-fixture/nonexistent-database");
    let record = json!({"task_id":"fixture-task", "status":"queued"});
    let (provider, calls) = build_proxy(&fixture, [Ok(vec![record.clone()])]);
    let proxy = provider.acquire().unwrap();

    assert_eq!(
        operation(proxy, 1, TASKS, json!({"filter":{"owner_id":"foreign"}})),
        (403, json!({"error":"not_allowed"}))
    );
    assert_eq!(
        operation(proxy, 4, TASKS, json!({})),
        (403, json!({"error":"not_allowed"}))
    );
    assert!(calls.lock().unwrap().is_empty());

    let response = operation(
        proxy,
        1,
        TASKS,
        json!({"filter":{"status":"queued"},"limit":3}),
    );
    assert_eq!(
        response,
        (200, json!({"status":"ok","result":{"rows":[record]}}))
    );
    let calls = calls.lock().unwrap();
    let [query] = calls.as_slice() else {
        panic!("expected one admitted query");
    };
    assert_eq!(
        (query.role.as_str(), query.owner.as_str()),
        ("forge_agent", "alice")
    );
    assert_eq!(
        query.params,
        [Some("alice".into()), Some(json!("queued").to_string())]
    );
    assert!(query.sql.contains("t.owner_id=$1"));
    assert!(query.sql.contains("LIMIT 3"));
    assert!(query.audit.is_none());
}

#[test]
fn http_write_keeps_audit_bound_to_the_operation_and_maps_the_result() {
    let fixture = ConfigFixture::new("/owned-fixture/nonexistent-database");
    let (provider, calls) = build_proxy(&fixture, [Ok(vec![Value::Null]), Ok(vec![json!(true)])]);
    let proxy = provider.acquire().unwrap();
    let notification = operation(proxy, 1, "notify.forge_agent_jobs", json!({}));
    assert_eq!(
        notification,
        (
            200,
            json!({"status":"ok","result":{"notified":"forge_agent_jobs"}})
        )
    );
    let advertise = operation(
        proxy,
        4,
        "fn.forge_agent_worker_api.advertise",
        json!({"p_model":"fixture-model","p_ready":true}),
    );
    assert_eq!(
        advertise,
        (200, json!({"status":"ok","result":{"value":true}}))
    );

    let calls = calls.lock().unwrap();
    let [notification, advertise] = calls.as_slice() else {
        panic!("expected two writes");
    };
    let audit = notification.audit.as_ref().unwrap();
    assert_eq!(audit.caller, "coordinator");
    assert_eq!(audit.actor, "coordinator");
    assert_eq!(audit.operation, "notify.forge_agent_jobs");
    assert_eq!(audit.args, json!({}));
    assert_eq!(notification.params, [Some("forge_agent_jobs".into())]);
    assert_eq!(
        (advertise.role.as_str(), advertise.owner.as_str()),
        ("forge_gpu_worker", "alice")
    );
    assert_eq!(
        advertise.audit.as_ref().unwrap().operation,
        "function.forge_agent_worker_api.advertise"
    );
    assert_eq!(
        advertise.params,
        [Some("fixture-model".into()), Some("true".into())]
    );
}

#[test]
fn database_errors_release_capacity_and_a_closed_proxy_rejects_new_queries() {
    let fixture = ConfigFixture::new("/owned-fixture/nonexistent-database");
    let replies = (0..25)
        .map(|_| Err(ProxyError::Database))
        .chain([Ok(vec![json!({"count":2})])]);
    let (provider, calls) = build_proxy(&fixture, replies);
    let proxy = provider.acquire().unwrap();
    for _ in 0..25 {
        assert_eq!(
            proxy.execute(ProxyCommand {
                bearer: format!("{:064x}", 1),
                operation: TASKS.into(),
                args: json!({}),
            }),
            Err(ProxyError::Database)
        );
    }
    assert_eq!(
        operation(proxy, 1, "read.forge_agent.coding_tasks.count", json!({})),
        (200, json!({"status":"ok","result":{"count":2}}))
    );

    proxy.shutdown();
    assert_eq!(
        operation(proxy, 1, TASKS, json!({})),
        (503, json!({"error":"closed"}))
    );
    assert_eq!(calls.lock().unwrap().len(), 26);
}

#[test]
fn bounded_rows_reject_the_first_value_over_each_limit() {
    let mut rows = ProxyRows::default();
    for _ in 0..10_000 {
        rows.push(Value::Null).unwrap();
    }
    assert_eq!(rows.push(Value::Null), Err(ProxyError::TooLarge));
    assert_eq!(rows.into_values().len(), 10_000);

    let mut bytes = ProxyRows::default();
    bytes
        .push(Value::String("x".repeat(16 * 1024 * 1024 - 3)))
        .unwrap();
    assert_eq!(bytes.push(Value::Null), Err(ProxyError::TooLarge));
    assert_eq!(bytes.into_values().len(), 1);
}
