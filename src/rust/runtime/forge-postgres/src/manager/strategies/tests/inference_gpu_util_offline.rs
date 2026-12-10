//! Offline ScriptedSessionProvider & in-memory double tests for:
//! gpu_store (DirectGpuStore), postfix_ledger,
//! util/workspace_snapshot, and task/admin + manager/admin + dao/admin.

use crate::boot::memory::{FixtureRow, ScriptedReply, ScriptedSessionProvider};
use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::dao::{AdminDao, PostfixLedgerDao};
use crate::io_client::{
    AdminExecution, AdminQuery, CrudConnection, HeldObservation, HeldQuery, HeldReadClient, Wake,
    WakeProvider, WakeSubscription,
};
use crate::manager::admin::{AdminGrant, AdminManager};
use crate::manager::strategies::delivery::publication_store_adapter::RetryingPublicationListener;
use crate::manager::strategies::gpu_store::{job_from_json, DirectGpuStore};
use crate::manager::strategies::postfix_ledger::PgPostfixLedger;
use crate::task::{
    AdminAction, AdminColumn, AdminColumnType, AdminError, AdminInput, AdminKeyValue,
    AdminOperation, AdminOutcome, AdminRequest, AdminTarget, AdminTask,
};
use crate::util::workspace_snapshot::{ascii_size, hex, valid, valid_transcript};
use forge_core::io_client::IoClient;
use forge_core::task::Task;
use forge_work::native_ci_postfix::PostfixLedgerPort;
use forge_work::worker::gpu::GpuStorePort;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

struct DummyWakeSub;
impl WakeSubscription for DummyWakeSub {
    fn wait(&mut self, _timeout: Duration) -> Wake {
        Wake::Signal
    }
}
struct DummyWake;
impl WakeProvider for DummyWake {
    fn subscribe(&self) -> Result<Box<dyn WakeSubscription>, crate::AdapterError> {
        Ok(Box::new(DummyWakeSub))
    }
}

struct MockHeldClient {
    row: Option<String>,
}
impl HeldReadClient for MockHeldClient {
    fn acquire(&self, _query: HeldQuery<'_>) -> Result<Option<HeldObservation>, String> {
        Ok(self.row.clone().map(|value| HeldObservation {
            value,
            guard: Box::new(42u8),
        }))
    }
}

struct MockAdminClient;
impl IoClient for MockAdminClient {
    type Request = AdminQuery;
    type Response = AdminOutcome;
    type Error = AdminError;
    fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
        match request.operation {
            AdminExecution::Ddl { outcome, .. } => Ok(outcome),
            AdminExecution::Delete(_) => Ok(AdminOutcome::RowDeleted(Some(BTreeMap::from([(
                "id".into(),
                "1".into(),
            )])))),
        }
    }
}

#[test]
fn gpu_store_postfix_ledger_admin_and_workspace_snapshot_work_offline() {
    let sessions = ScriptedSessionProvider::new();
    let uid = Uuid::new_v4();
    let tok = Uuid::new_v4();

    sessions.on_sql(
        "forge_agent_worker_api.advertise",
        ScriptedReply::Affected(1),
    );
    sessions.on_sql(
        "forge_agent_worker_api.next_model",
        ScriptedReply::Rows(vec![FixtureRow::new().opt_text("m", Some("qwen"))]),
    );
    sessions.on_sql(
        "forge_agent_worker_api.claim",
        ScriptedReply::json_col(json!({
            "run_id": uid.to_string(),
            "attempt_token": tok.to_string(),
            "model": "qwen",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 64,
            "temperature": 0.1,
        })),
    );
    sessions.on_sql(
        "forge_agent_worker_api.renew",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );
    sessions.on_sql(
        "forge_agent_worker_api.publish",
        ScriptedReply::Rows(vec![FixtureRow::new().bool("b", true)]),
    );

    let f =
        DatabaseSessionFactory::with_provider(PgConfig::new("codex"), Arc::new(sessions.clone()));
    let mut gpu = DirectGpuStore::with_clients(
        f,
        RetryingPublicationListener::with_provider(Arc::new(DummyWake)),
    );
    gpu.advertise("qwen", true).unwrap();
    assert_eq!(
        gpu.next_model(&["qwen".into()]).unwrap().as_deref(),
        Some("qwen")
    );
    let job = gpu.claim("qwen").unwrap().unwrap();
    assert_eq!(job.model, "qwen");
    assert!(gpu.renew(&job.run_id, &job.attempt_token).unwrap());
    gpu.publish(&job.run_id, &job.attempt_token, &json!({"ok": true}))
        .unwrap();
    assert!(job_from_json(&json!({"run_id": 1})).is_err());

    // PgPostfixLedger
    let ledger = PgPostfixLedger::with_dao(PostfixLedgerDao::new(Box::new(MockHeldClient {
        row: Some("a".repeat(64)),
    })));
    let lock = ledger.acquire("codex", "homelab", uid, uid, uid).unwrap();
    assert_eq!(lock.event_id(), uid);
    assert_eq!(lock.source_digest(), &"a".repeat(64));
    let empty_ledger = PgPostfixLedger::with_dao(PostfixLedgerDao::new(Box::new(MockHeldClient {
        row: None,
    })));
    assert!(empty_ledger
        .acquire("codex", "homelab", uid, uid, uid)
        .is_err());

    // AdminTask + AdminManager + AdminDao
    let target = AdminTarget {
        schema: "forge_agent".into(),
        table: "items".into(),
    };
    let grant = AdminGrant {
        subject: "ops".into(),
        target: target.clone(),
        operations: BTreeSet::from([
            AdminOperation::CreateTable,
            AdminOperation::AddColumn,
            AdminOperation::DeleteRow,
        ]),
    };
    let dao = AdminDao::new(
        Arc::new(MockAdminClient),
        Arc::new(CrudConnection {
            config: tokio_postgres::Config::new(),
            password_file: None,
        }),
    );
    let task = AdminTask::new(AdminManager::new(vec![grant], dao));
    assert!(task.admits("ops", AdminOperation::CreateTable));
    assert!(!task.admits("guest", AdminOperation::CreateTable));
    assert_eq!(
        task.run(AdminInput {
            subject: "ops".into(),
            request: AdminRequest {
                target: target.clone(),
                action: AdminAction::CreateTable {
                    columns: vec![AdminColumn {
                        name: "id".into(),
                        kind: AdminColumnType::from_name("bigint").unwrap(),
                        identity: true,
                        not_null: true,
                    }],
                    primary_key: vec!["id".into()],
                },
            },
        })
        .unwrap(),
        AdminOutcome::TableCreated
    );
    assert_eq!(
        task.run(AdminInput {
            subject: "ops".into(),
            request: AdminRequest {
                target: target.clone(),
                action: AdminAction::AddColumn {
                    column: AdminColumn {
                        name: "note".into(),
                        kind: AdminColumnType::Text,
                        identity: false,
                        not_null: false,
                    },
                },
            },
        })
        .unwrap(),
        AdminOutcome::ColumnAdded
    );
    assert!(matches!(
        task.run(AdminInput {
            subject: "ops".into(),
            request: AdminRequest {
                target: target.clone(),
                action: AdminAction::DeleteRow {
                    key: BTreeMap::from([("id".into(), AdminKeyValue::Integer(1))]),
                },
            },
        })
        .unwrap(),
        AdminOutcome::RowDeleted(Some(_))
    ));
    assert_eq!(
        task.run(AdminInput {
            subject: "guest".into(),
            request: AdminRequest {
                target,
                action: AdminAction::DeleteRow {
                    key: BTreeMap::new()
                },
            },
        })
        .unwrap_err(),
        AdminError::Denied
    );

    // util/workspace_snapshot
    assert!(hex(&"0a".repeat(16), 32));
    assert!(!hex("ZZ", 2));
    assert!(valid_transcript(&json!([
        {"role": "user", "content": "hi"},
        {"role": "assistant", "content": "hello"},
    ])));
    assert!(!valid_transcript(
        &json!([{"role": "user", "content": "odd"}])
    ));
    let good = json!({
        "chat": {
            "selected": 0,
            "conversations": [{
                "draft": "",
                "messages": [{"role": "user", "content": "q"}, {"role": "assistant", "content": "a"}],
                "chat_id": uid.to_string(),
                "revision": 1,
            }],
            "pending_run": {
                "chat_id": uid.to_string(),
                "idempotency_key": Uuid::new_v4().to_string(),
                "expected_revision": 1,
            },
        },
        "workbench": {
            "node_key": "src.lib",
            "project": "homelab",
            "entry": Value::Null,
        },
        "workbench_open": true,
    });
    assert!(valid(&good));
    assert!(!valid(&json!({"chat": {}})));
    assert!(ascii_size(&good) > 10);
}
