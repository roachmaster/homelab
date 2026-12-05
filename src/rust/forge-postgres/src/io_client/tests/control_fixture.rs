//! Stateful statement boundary for exercising authenticated task controls in a branch checkout.
//! PostgreSQL implements the cancel function in the protected suite. This fixture records its
//! inputs, returns its committed response on replay, and discards failed transactions.
use crate::{
    io_client::{
        DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
        StatementResult, TransactionBody, TransactionMode,
    },
    AdapterError, Tx,
};
use serde_json::{json, Value};

#[path = "control_plan.rs"]
mod plan;
#[path = "control_review.rs"]
mod review;
pub use review::{ReviewProjection, REPAIR_CHILD, REVIEW};
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{FromSqlOwned, IsNull, Type};
use uuid::Uuid;

pub const TASK: Uuid = Uuid::from_u128(0xef9990baa14348079fa3c8c0302bc601);
pub const PLAN_ATTEMPT: Uuid = Uuid::from_u128(0x33333333345640128888000000000001);
const EVENT: Uuid = Uuid::from_u128(23);
const OWNER: &str = "mcp-fixture";
const PROJECT: &str = "homelab";

#[derive(Default, Clone, Debug)]
pub struct ControlProjection {
    pub mode: String,
    pub status: String,
    pub decisions: Vec<Uuid>,
    pub notifications: Vec<String>,
    pub decision_event: Option<Value>,
    pub review: Option<ReviewProjection>,
    receipt: Option<(String, String, String, Value)>,
    pub receipt_key: Option<String>,
    pub cancellation_calls: Vec<String>,
    pub commits: usize,
    pub rollbacks: usize,
    pub events: usize,
    pub revision: i64,
}

#[derive(Clone)]
pub struct ControlDatabase(Arc<Mutex<ControlProjection>>);
impl ControlDatabase {
    pub fn at_revision(revision: i64) -> Self {
        Self(Arc::new(Mutex::new(ControlProjection {
            revision,
            mode: "plan".into(),
            status: "awaiting_review".into(),
            ..Default::default()
        })))
    }
    pub fn for_review(schedulable: bool) -> Self {
        let db = Self::at_revision(7);
        {
            let mut state = db.0.lock().unwrap();
            state.mode = "implement".into();
            state.review = Some(ReviewProjection::new(schedulable));
        }
        db
    }
    pub fn projection(&self) -> ControlProjection {
        self.0.lock().unwrap().clone()
    }
}

struct Session {
    database: ControlDatabase,
}
struct Transaction<'a>(&'a mut ControlProjection);
fn value<T: FromSqlOwned>(s: &Statement<'_>, i: usize, ty: Type) -> T {
    let mut bytes = Default::default();
    assert!(matches!(
        s.parameters[i].to_sql_checked(&ty, &mut bytes).unwrap(),
        IsNull::No
    ));
    T::from_sql(&ty, &bytes).unwrap()
}
fn scoped(s: &Statement<'_>) {
    assert_eq!(value::<String>(s, 0, Type::TEXT), OWNER);
    assert_eq!(value::<String>(s, 1, Type::TEXT), PROJECT);
    assert_eq!(value::<Uuid>(s, 2, Type::UUID), TASK);
}
fn one(column: FixtureColumn) -> StatementResult {
    StatementResult::OptionalRow(Some(DatabaseRow::fixture(vec![column])))
}
fn schema(s: &Statement<'_>) -> StatementResult {
    assert_eq!(s.sql, "SELECT forge_schema_api.admit($1,$2)");
    one(FixtureColumn::new("admit", Type::TEXT, &"ready"))
}
impl SessionProvider for ControlDatabase {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(Session {
            database: self.clone(),
        }))
    }
}
impl StatementClient for Session {
    fn execute(&mut self, s: Statement<'_>) -> Result<StatementResult, AdapterError> {
        Ok(schema(&s))
    }
}
impl SessionClient for Session {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        assert_eq!(mode, TransactionMode::Default);
        let mut saved = self.database.0.lock().unwrap();
        let mut staged = saved.clone();
        let result = body(&mut Tx::new(&mut Transaction(&mut staged)));
        if result.is_ok() {
            staged.commits += 1;
            *saved = staged;
        } else {
            saved.rollbacks += 1;
        }
        result
    }
}

const LOCK_SCOPE: &str =
    "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1::text, $2::bigint))";
const TASK_MODE: &str = "SELECT mode FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE";
const LOCKED_TASK: &str = "SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE";
const PLAN_RECEIPT: &str = "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4";
const PRIOR_DECISION: &str = "SELECT action,intent_digest,receipt_json FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4";
const CANCEL_RECEIPT: &str = "SELECT 1 FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4 AND action='cancel'";
const CANCEL: &str = "SELECT forge_pg_proxy_api.coding_workflow_cancel($1,$2,$3,$4,$5,$6,$7)";
const TASK_SUMMARY: &str = "SELECT t.id, t.correlation_id, t.project_alias, t.base_revision, t.mode, t.agent_profile, t.recipe_digest, t.status, t.revision, t.created_at, t.title, t.workflow_required, w.phase AS workflow_phase FROM forge_agent.coding_tasks t LEFT JOIN forge_agent.coding_workflows w ON (w.owner_id, w.project_alias, w.workflow_id) = (t.owner_id, t.project_alias, t.workflow_id) WHERE t.owner_id=$1 AND t.project_alias=$2 AND t.id=$3";
const LAST_EVENT: &str = "SELECT event_id FROM forge_agent.coding_events WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND payload->>'revision' = $4 ORDER BY sequence DESC LIMIT 1";

fn row(columns: Vec<FixtureColumn>) -> StatementResult {
    StatementResult::Rows(vec![DatabaseRow::fixture(columns)])
}
impl Transaction<'_> {
    fn cancel(&mut self, s: &Statement<'_>) -> StatementResult {
        assert_eq!(value::<String>(s, 0, Type::TEXT), PROJECT);
        assert_eq!(value::<Uuid>(s, 1, Type::UUID), TASK);
        assert_eq!(value::<i64>(s, 2, Type::INT8), 1);
        assert_eq!(value::<String>(s, 4, Type::TEXT), "operator");
        assert_eq!(value::<String>(s, 5, Type::TEXT), OWNER);
        assert_eq!(value::<String>(s, 6, Type::TEXT), "operator_request");
        let key = value::<String>(s, 3, Type::TEXT);
        self.0.cancellation_calls.push(key.clone());
        match &self.0.receipt_key {
            None => {
                self.0.receipt_key = Some(key);
                self.0.status = "cancelled".into();
                self.0.events += 1;
                self.0.revision += 1;
            }
            Some(prior) => assert_eq!(prior, &key, "replay used a different storage identity"),
        }
        let receipt = json!({"project_alias":PROJECT,"task_id":TASK,"base_revision":1,"revision":self.0.revision,"status":"cancelled"});
        one(FixtureColumn::new("receipt", Type::JSONB, &receipt))
    }

    fn summary(&self) -> StatementResult {
        let timestamp = chrono::DateTime::from_timestamp(1700000000, 0).unwrap();
        let mut cols = vec![
            FixtureColumn::new("id", Type::UUID, &TASK),
            FixtureColumn::new("correlation_id", Type::UUID, &EVENT),
            FixtureColumn::new("revision", Type::INT8, &self.0.revision),
            FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &timestamp),
        ];
        for (name, text) in [
            ("project_alias", PROJECT),
            ("base_revision", &"a".repeat(40)),
            ("mode", self.0.mode.as_str()),
            ("agent_profile", "grok-primary"),
            ("recipe_digest", &"b".repeat(64)),
            ("status", self.0.status.as_str()),
        ] {
            cols.push(FixtureColumn::new(name, Type::TEXT, &text));
        }
        row(cols)
    }
}
impl StatementClient for Transaction<'_> {
    fn execute(&mut self, s: Statement<'_>) -> Result<StatementResult, AdapterError> {
        Ok(match s.sql {
            "SELECT forge_schema_api.admit($1,$2)" => schema(&s),
            LOCK_SCOPE => {
                assert_eq!(
                    value::<String>(&s, 0, Type::TEXT),
                    format!("{OWNER}\n{PROJECT}")
                );
                StatementResult::Affected(1)
            }
            TASK_MODE => {
                scoped(&s);
                one(FixtureColumn::new("mode", Type::TEXT, &self.0.mode))
            }
            LOCKED_TASK => {
                scoped(&s);
                self.locked_task()
            }
            PLAN_RECEIPT | PRIOR_DECISION => {
                scoped(&s);
                let key = value::<String>(&s, 3, Type::TEXT);
                match &self.0.receipt {
                    Some((action, saved, intent, receipt)) if saved == &key => row(vec![
                        FixtureColumn::new("action", Type::TEXT, action),
                        FixtureColumn::new("intent_digest", Type::TEXT, intent),
                        FixtureColumn::new("receipt_json", Type::JSONB, receipt),
                    ]),
                    _ => StatementResult::Rows(vec![]),
                }
            }
            CANCEL_RECEIPT => {
                scoped(&s);
                if self.0.receipt_key.as_ref() == Some(&value(&s, 3, Type::TEXT)) {
                    row(vec![])
                } else {
                    StatementResult::Rows(vec![])
                }
            }
            CANCEL => self.cancel(&s),
            TASK_SUMMARY => {
                scoped(&s);
                self.summary()
            }
            LAST_EVENT => {
                scoped(&s);
                assert_eq!(
                    value::<String>(&s, 3, Type::TEXT),
                    self.0.revision.to_string()
                );
                row(vec![FixtureColumn::new("event_id", Type::UUID, &EVENT)])
            }
            _ if self.0.review.is_some() => self.review_statement(&s),
            _ => self.plan_statement(&s),
        })
    }
}
