//! Script only the PostgreSQL calls issued by the installed supervisor registrar.
use super::{arg, WorkspaceDatabase};
use crate::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementResult, TransactionBody, TransactionMode,
};
use crate::{AdapterError, Tx};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_postgres::types::Type;
use uuid::Uuid;

#[derive(Clone)]
pub struct SupervisorWire(pub Arc<WorkspaceDatabase>);
impl SessionProvider for SupervisorWire {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(self.clone()))
    }
}
impl SessionClient for SupervisorWire {
    fn transaction(
        &mut self,
        _: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        body(&mut Tx::new(self))
    }
}
fn one(column: FixtureColumn) -> StatementResult {
    StatementResult::OptionalRow(Some(DatabaseRow::fixture(vec![column])))
}
impl StatementClient for SupervisorWire {
    fn execute(&mut self, s: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let saved = self.0.saved.lock().unwrap();
        let orders = self.0.orders.lock().unwrap();
        let sequence = self.0.sequence.lock().unwrap();
        let generation =
            |lease: &Uuid| (sequence.iter().position(|id| id == lease).unwrap() + 1) as i64;
        let mut observations = self.0.observations.lock().unwrap();
        match s.sql {
            "SELECT forge_workspace_supervisor_api.probe($1,$2,$3,$4)" => {
                let lease: Uuid = arg(&s, 0, Type::UUID);
                let obs = &observations[&lease];
                assert_eq!(obs["job_uid"], arg::<Uuid>(&s, 1, Type::UUID).to_string());
                assert_eq!(obs["pod_uid"], arg::<Uuid>(&s, 2, Type::UUID).to_string());
                let unknown: bool = arg(&s, 3, Type::BOOL);
                let status = if unknown {
                    self.0
                        .probes
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or_else(|| "tracking".into())
                } else {
                    "observed".into()
                };
                Ok(one(FixtureColumn::new("probe", Type::TEXT, &status)))
            }
            "SELECT forge_schema_api.admit($1,$2)" => {
                Ok(one(FixtureColumn::new("admit", Type::TEXT, &"ready")))
            }
            "SELECT * FROM forge_workspace_supervisor_api.pending()" => {
                let mut rows = vec![];
                for (lease, intent) in orders.iter() {
                    let state = saved.as_ref().unwrap();
                    let obs = observations.get(lease);
                    if state["writer"][intent["kind"].as_str().unwrap()]["lease"]
                        != lease.to_string()
                        || obs.is_some_and(|v| v.get("stop").is_some())
                    {
                        continue;
                    }
                    let uid = |key: &str| -> Option<Uuid> {
                        obs.and_then(|o| o[key].as_str())?.parse().ok()
                    };
                    rows.push(DatabaseRow::fixture(vec![
                        FixtureColumn::new("lease", Type::UUID, lease),
                        FixtureColumn::new("intent", Type::JSONB, intent),
                        FixtureColumn::new("generation", Type::INT8, &generation(lease)),
                        FixtureColumn::new("job_uid", Type::UUID, &uid("job_uid")),
                        FixtureColumn::new("pod_uid", Type::UUID, &uid("pod_uid")),
                    ]));
                }
                Ok(StatementResult::Rows(rows))
            }
            "SELECT forge_workspace_supervisor_api.writer_grant_with_claim($1,$2,$3)" => {
                let lease: Uuid = arg(&s, 0, Type::UUID);
                let job: Uuid = arg(&s, 1, Type::UUID);
                let pod: Uuid = arg(&s, 2, Type::UUID);
                let row = observations
                    .entry(lease)
                    .or_insert_with(|| json!({"job_uid":job,"pod_uid":pod,"result":null}));
                let grant = (row["job_uid"] == job.to_string()
                    && row["pod_uid"] == pod.to_string())
                .then(|| {
                    let mut g = orders[&lease].clone();
                    g["job_uid"] = json!(job);
                    g["pod_uid"] = json!(pod);
                    g["generation"] = json!(generation(&lease));
                    g
                });
                Ok(one(FixtureColumn::new("bind_pod", Type::JSONB, &grant)))
            }
            "SELECT forge_workspace_supervisor_api.record_stop($1,$2,$3,$4)"
            | "SELECT forge_workspace_supervisor_api.record_prepared($1,$2,$3,$4)"
            | "SELECT forge_workspace_supervisor_api.record_oom($1,$2,$3,$4)" => {
                let lease: Uuid = arg(&s, 0, Type::UUID);
                let row = observations.get_mut(&lease).unwrap();
                assert_eq!(row["job_uid"], arg::<Uuid>(&s, 1, Type::UUID).to_string());
                assert_eq!(row["pod_uid"], arg::<Uuid>(&s, 2, Type::UUID).to_string());
                let evidence: Value = arg(&s, 3, Type::JSONB);
                assert_eq!(
                    s.sql.contains("record_oom"),
                    evidence["outcome"]["status"] == "oom_killed"
                );
                assert!(row.get("stop").is_none());
                if s.sql.contains("record_prepared") {
                    row["verification_input"] = evidence["outcome"]["checkout"].clone();
                }
                row["stop"] = evidence.clone();
                if evidence["outcome"]["status"] != "prepared" {
                    row["result"] = evidence;
                }
                Ok(one(FixtureColumn::new("record_stop", Type::BOOL, &true)))
            }
            "SELECT forge_workspace_supervisor_api.verified_publish_receipt($1,$2,$3)" => {
                let lease: Uuid = arg(&s, 0, Type::UUID);
                let job: Uuid = arg(&s, 1, Type::UUID);
                let pod: Uuid = arg(&s, 2, Type::UUID);
                let obs = observations.get(&lease);
                let intent = orders.get(&lease);
                let receipts = self.0.publish_receipts.lock().unwrap();
                let value = intent.and_then(|intent| {
                    let row = obs?;
                    if intent["kind"] != "Publish"
                        || row["job_uid"] != job.to_string()
                        || row["pod_uid"] != pod.to_string()
                    {
                        return None;
                    }
                    let receipt_id: Uuid =
                        intent["publish"]["receipt_id"].as_str()?.parse().ok()?;
                    let r = receipts.get(&receipt_id)?;
                    Some(json!({
                        "receipt_id": r["receipt_id"],
                        "lease": lease,
                        "source_lease": r["source_lease"],
                        "target_ref": r["target_ref"],
                        "verification_digest": r["verification_digest"],
                        "receipt": r["checkout"],
                    }))
                });
                Ok(one(FixtureColumn::new(
                    "verified_publish_receipt",
                    Type::JSONB,
                    &value,
                )))
            }
            "SELECT forge_workspace_supervisor_api.record_published($1,$2,$3,$4)" => {
                let lease: Uuid = arg(&s, 0, Type::UUID);
                let job: Uuid = arg(&s, 1, Type::UUID);
                let pod: Uuid = arg(&s, 2, Type::UUID);
                let evidence: Value = arg(&s, 3, Type::JSONB);
                let row = observations.get_mut(&lease).unwrap();
                assert_eq!(row["job_uid"], job.to_string());
                assert_eq!(row["pod_uid"], pod.to_string());
                let intent = &orders[&lease];
                let receipt_id: Uuid = intent["publish"]["receipt_id"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                let receipts = self.0.publish_receipts.lock().unwrap();
                let r = &receipts[&receipt_id];
                row["stop"] = evidence.clone();
                row["result"] = evidence;
                let settled = Some(json!({
                    "owner_id": r["owner_id"],
                    "project_alias": r["project_alias"],
                    "agent": r["agent"],
                    "repository": "roachmaster/homelab",
                    "ref_name": r["target_ref"],
                    "before_oid": r["checkout"]["fetched_feature"],
                    "after_oid": r["checkout"]["candidate"],
                    "tree_sha": r["checkout"]["candidate_tree"],
                    "verification_digest": r["verification_digest"],
                    "receipt_id": r["receipt_id"],
                    "replayed": false,
                }));
                Ok(one(FixtureColumn::new(
                    "record_published",
                    Type::JSONB,
                    &settled,
                )))
            }
            sql if sql.contains("set_config('forge.kernel_owner'") => {
                Ok(StatementResult::Affected(1))
            }
            sql if sql.contains("FROM forge_kernel.orchestrations") => {
                Ok(StatementResult::Rows(Vec::new()))
            }
            sql if sql.contains("INSERT INTO forge_kernel.") => Ok(StatementResult::Affected(1)),
            other => panic!("unexpected controller statement {other}"),
        }
    }
}
