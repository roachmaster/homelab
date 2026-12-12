//! Stateful SQL boundary for exercising registered workspace clients across components.
//! Transactions commit only after the caller's complete transaction body succeeds.
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementKind, StatementResult,
    TransactionBody, TransactionClient, TransactionMode,
};
use crate::{AdapterError, Tx};
use forge_work::worker::workspace_sync::{Assignment, SyncScope, Target};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::Mutex;
use tokio_postgres::types::{FromSqlOwned, IsNull, Type};
use uuid::Uuid;
const SQL_LATEST: &str = "SELECT jsonb_build_object('sequence',sequence,'revision',revision) FROM forge_agent.workspace_main_target WHERE owner_id=$1 AND project_alias=$2";
const SQL_LOCK: &str = "SELECT state FROM forge_agent.workspace_sync WHERE owner_id=$1 AND project_alias=$2 AND agent=$3 FOR UPDATE";
const SQL_ENROLL: &str = "INSERT INTO forge_agent.workspace_sync (owner_id,project_alias,agent,namespace,claim,state) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT (owner_id,project_alias,agent) DO NOTHING";
const SQL_SAVE: &str = "UPDATE forge_agent.workspace_sync SET state=$4 WHERE owner_id=$1 AND project_alias=$2 AND agent=$3";

#[derive(Default)]
pub struct WorkspaceDatabase {
    assignment: Option<Assignment>,
    probes: Mutex<std::collections::VecDeque<String>>,
    saved: Mutex<Option<Value>>,
    desired: Mutex<Option<Target>>,
    orders: Mutex<BTreeMap<Uuid, Value>>,
    sequence: Mutex<Vec<Uuid>>,
    observations: Mutex<BTreeMap<Uuid, Value>>,
    publish_receipts: Mutex<BTreeMap<Uuid, Value>>,
}
impl WorkspaceDatabase {
    /// Script the time-dependent replies of the disposable PostgreSQL observation boundary.
    pub fn probe_replies(&self, states: &[&str]) {
        *self.probes.lock().unwrap() = states.iter().map(|s| s.to_string()).collect();
    }
    pub fn assigned(assignment: Assignment) -> Self {
        Self {
            assignment: Some(assignment),
            ..Default::default()
        }
    }
    pub fn desire(&self, target: Target) {
        *self.desired.lock().unwrap() = Some(target);
    }
    /// Inspect the committed row after a transaction, including releases and rejected writes.
    pub fn committed_state(&self) -> Option<Value> {
        self.saved.lock().unwrap().clone()
    }
    pub fn orders(&self) -> BTreeMap<Uuid, Value> {
        self.orders.lock().unwrap().clone()
    }
    /// The checkout submitted at the protected verification SQL boundary.
    pub fn verification_input(&self, lease: Uuid) -> Option<Value> {
        self.observations
            .lock()
            .unwrap()
            .get(&lease)?
            .get("verification_input")
            .cloned()
    }
    pub fn observe(&self, lease: Uuid, evidence: Value) {
        assert!(
            self.orders.lock().unwrap().contains_key(&lease),
            "unknown workspace Job"
        );
        self.observations.lock().unwrap().insert(lease, evidence);
    }
}
impl TransactionClient for WorkspaceDatabase {
    fn execute(
        &self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        assert_eq!(mode, TransactionMode::Default);
        let mut saved = self.saved.lock().unwrap();
        let mut transaction = Row {
            assignment: self.assignment.clone().unwrap_or_else(assignment),
            saved: saved.clone(),
            desired: self.desired.lock().unwrap().clone(),
            locked: false,
            sequence: self.sequence.lock().unwrap().clone(),
            orders: self.orders.lock().unwrap().clone(),
            observations: self.observations.lock().unwrap().clone(),
            publish_receipts: self.publish_receipts.lock().unwrap().clone(),
        };
        body(&mut Tx::new(&mut transaction))?;
        *saved = transaction.saved;
        *self.orders.lock().unwrap() = transaction.orders;
        *self.sequence.lock().unwrap() = transaction.sequence;
        *self.publish_receipts.lock().unwrap() = transaction.publish_receipts;
        Ok(())
    }
}

struct Row {
    assignment: Assignment,
    desired: Option<Target>,
    saved: Option<Value>,
    locked: bool,
    sequence: Vec<Uuid>,
    orders: std::collections::BTreeMap<Uuid, Value>,
    observations: BTreeMap<Uuid, Value>,
    publish_receipts: BTreeMap<Uuid, Value>,
}

fn arg<T: FromSqlOwned>(request: &Statement<'_>, index: usize, kind: Type) -> T {
    let mut raw = Default::default();
    assert!(matches!(
        request.parameters[index]
            .to_sql_checked(&kind, &mut raw)
            .unwrap(),
        IsNull::No
    ));
    T::from_sql(&kind, &raw).unwrap()
}

impl StatementClient for Row {
    fn execute(&mut self, request: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let assignment = &self.assignment;
        assert_eq!(
            arg::<String>(&request, 0, Type::TEXT),
            assignment.scope.owner
        );
        assert_eq!(
            arg::<String>(&request, 1, Type::TEXT),
            assignment.scope.project
        );
        if request.sql == SQL_LATEST {
            assert_eq!(request.kind, StatementKind::OptionalRow);
            assert!(
                self.locked,
                "desired revision must be read after acquiring the workspace lock"
            );
            assert_eq!(request.parameters.len(), 2);
            let row = self.desired.as_ref().map(|target| {
                DatabaseRow::fixture(vec![FixtureColumn::new(
                    "jsonb_build_object",
                    Type::JSONB,
                    &serde_json::json!(target),
                )])
            });
            return Ok(StatementResult::OptionalRow(row));
        }
        assert_eq!(
            arg::<String>(&request, 2, Type::TEXT),
            assignment.scope.agent
        );
        match (request.sql, request.kind) {
            (
                "SELECT forge_agent.record_verified_publish_receipt($1,$2,$3,$4,$5,$6,$7,$8)",
                StatementKind::OptionalRow,
            ) => {
                let source_lease = arg::<Uuid>(&request, 3, Type::UUID);
                let digest = arg::<String>(&request, 4, Type::TEXT);
                let verified_by = arg::<String>(&request, 5, Type::TEXT);
                let candidate_commit = arg::<String>(&request, 6, Type::TEXT);
                let candidate_tree = arg::<String>(&request, 7, Type::TEXT);
                let is_hex40 = |value: &str| {
                    value.len() == 40
                        && value
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                };
                if !is_hex40(&candidate_commit) || !is_hex40(&candidate_tree) {
                    return Err(AdapterError::Protocol(
                        "invalid verified publish receipt arguments".into(),
                    ));
                }
                let Some(checkout) = self
                    .observations
                    .get(&source_lease)
                    .and_then(|o| o.get("verification_input"))
                    .cloned()
                else {
                    return Err(AdapterError::Protocol(
                        "missing bundle-ready workspace verification input".into(),
                    ));
                };
                if checkout.get("candidate").and_then(Value::as_str)
                    != Some(candidate_commit.as_str())
                    || checkout.get("candidate_tree").and_then(Value::as_str)
                        != Some(candidate_tree.as_str())
                {
                    return Err(AdapterError::AccessDenied(
                        "verified publish receipt candidate mismatch".into(),
                    ));
                }
                if let Some((id, existing)) = self
                    .publish_receipts
                    .iter()
                    .find(|(_, r)| r["source_lease"] == source_lease.to_string())
                {
                    if existing["verification_digest"] != digest || existing["checkout"] != checkout
                    {
                        return Err(AdapterError::Protocol(
                            "verified publish receipt already exists with different digest or checkout"
                                .into(),
                        ));
                    }
                    return Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                        vec![FixtureColumn::new(
                            "record_verified_publish_receipt",
                            Type::UUID,
                            id,
                        )],
                    ))));
                }
                let receipt_id = Uuid::new_v4();
                self.publish_receipts.insert(
                    receipt_id,
                    serde_json::json!({
                        "receipt_id": receipt_id,
                        "owner_id": assignment.scope.owner,
                        "project_alias": assignment.scope.project,
                        "agent": assignment.scope.agent,
                        "source_lease": source_lease,
                        "verification_digest": digest,
                        "target_ref": format!("refs/heads/{}", assignment.branch),
                        "checkout": checkout,
                        "verified_by": verified_by,
                    }),
                );
                Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                    vec![FixtureColumn::new(
                        "record_verified_publish_receipt",
                        Type::UUID,
                        &receipt_id,
                    )],
                ))))
            }
            (
                "SELECT forge_agent.admit_workspace_job($1,$2,$3,$4,$5,$6,$7)",
                StatementKind::OptionalRow,
            ) => {
                let kind = arg::<String>(&request, 5, Type::TEXT);
                let lease = arg::<Uuid>(&request, 4, Type::UUID);
                let holder = arg::<Uuid>(&request, 3, Type::UUID);
                let main = arg::<String>(&request, 6, Type::TEXT);
                let state = self.saved.as_ref().unwrap();
                let writer = &state["writer"][&kind];
                assert_eq!(writer["holder"], holder.to_string());
                assert_eq!(writer["lease"], lease.to_string());
                assert_eq!(writer["target"]["revision"], main);
                let intent = if kind == "Publish" {
                    let receipt_id: Uuid = writer["verification_receipt_id"]
                        .as_str()
                        .and_then(|s| s.parse().ok())
                        .ok_or_else(|| {
                            AdapterError::Protocol("missing verified publication receipt".into())
                        })?;
                    let receipt = self.publish_receipts.get(&receipt_id).ok_or_else(|| {
                        AdapterError::Protocol("missing verified publication receipt".into())
                    })?;
                    if receipt["checkout"]["attempt"]["main_revision"] != main {
                        return Err(AdapterError::Protocol(
                            "missing verified publication receipt".into(),
                        ));
                    }
                    serde_json::json!({
                        "kind": "Publish",
                        "assignment": state["assignment"],
                        "main": main,
                        "lease": lease,
                        "repair": Value::Null,
                        "publish": {
                            "receipt_id": receipt_id,
                            "target_ref": receipt["target_ref"],
                            "verification_digest": receipt["verification_digest"],
                        }
                    })
                } else {
                    serde_json::json!({"kind":kind,"assignment":state["assignment"],"main":main,"lease":lease,
                        "repair":if kind=="Repair" {state["repair"].clone()} else {Value::Null}})
                };
                if !self.orders.contains_key(&lease) {
                    self.sequence.push(lease);
                }
                assert_eq!(
                    self.orders.entry(lease).or_insert_with(|| intent.clone()),
                    &intent
                );
                let mut receipt = self.observations.get(&lease).cloned().unwrap_or_else(
                    || serde_json::json!({"job_uid":null,"pod_uid":null,"result":null}),
                );
                receipt["intent"] = intent;
                Ok(StatementResult::OptionalRow(Some(DatabaseRow::fixture(
                    vec![FixtureColumn::new(
                        "admit_workspace_job",
                        Type::JSONB,
                        &receipt,
                    )],
                ))))
            }
            (SQL_ENROLL, StatementKind::Execute) => {
                assert_eq!(arg::<String>(&request, 3, Type::TEXT), assignment.namespace);
                assert_eq!(arg::<String>(&request, 4, Type::TEXT), assignment.claim);
                let existed = self.saved.is_some();
                self.saved
                    .get_or_insert_with(|| arg(&request, 5, Type::JSONB));
                Ok(StatementResult::Affected(u64::from(!existed)))
            }
            (SQL_LOCK, StatementKind::OptionalRow) => {
                self.locked = true;
                let row = self.saved.as_ref().map(|value| {
                    DatabaseRow::fixture(vec![FixtureColumn::new("state", Type::JSONB, value)])
                });
                Ok(StatementResult::OptionalRow(row))
            }
            (SQL_SAVE, StatementKind::Execute) => {
                assert!(self.locked && self.saved.is_some());
                self.saved = Some(arg(&request, 3, Type::JSONB));
                Ok(StatementResult::Affected(1))
            }
            _ => panic!("unexpected workspace SQL: {}", request.sql),
        }
    }
}

pub fn assignment() -> Assignment {
    Assignment {
        scope: SyncScope {
            owner: "owner".into(),
            project: "homelab".into(),
            agent: "grok".into(),
        },
        namespace: "cicd".into(),
        claim: "grok-workspace".into(),
        branch: "feature/grok".into(),
    }
}

#[path = "supervisor_wire.rs"]
mod supervisor_wire;
pub use supervisor_wire::SupervisorWire;
