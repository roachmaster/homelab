//! Stateful SQL double for kernel round 3 tests modeling RepeatableRead 40001 and retained sub_events.

use super::kernel_dual_write_confirm_tests::FakeHead;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementKind, StatementResult, TransactionBody, TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

#[derive(Clone, Debug)]
pub(super) struct FakeSubEvent {
    pub(super) correlation_id: Uuid,
    pub(super) seq: i64,
    pub(super) sub_event_id: Uuid,
    pub(super) node_role: String,
    pub(super) node_kind: String,
    pub(super) node_name: String,
    pub(super) actor_id: String,
    pub(super) idempotency_key: String,
    pub(super) causation_ids: Vec<Uuid>,
    pub(super) artifact_sha256: Option<String>,
    pub(super) payload: Value,
    pub(super) created_at: DateTime<Utc>,
}

impl FakeSubEvent {
    fn to_row(&self) -> DatabaseRow {
        DatabaseRow::fixture(vec![
            FixtureColumn::new("correlation_id", Type::UUID, &self.correlation_id),
            FixtureColumn::new("seq", Type::INT8, &self.seq),
            FixtureColumn::new("sub_event_id", Type::UUID, &self.sub_event_id),
            FixtureColumn::new("node_role", Type::TEXT, &self.node_role),
            FixtureColumn::new("node_kind", Type::TEXT, &self.node_kind),
            FixtureColumn::new("node_name", Type::TEXT, &self.node_name),
            FixtureColumn::new("actor_id", Type::TEXT, &self.actor_id),
            FixtureColumn::new("idempotency_key", Type::TEXT, &self.idempotency_key),
            FixtureColumn::new("causation_ids", Type::UUID_ARRAY, &self.causation_ids),
            FixtureColumn::new("artifact_sha256", Type::TEXT, &self.artifact_sha256),
            FixtureColumn::new("payload", Type::JSONB, &self.payload),
            FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &self.created_at),
        ])
    }
}

fn head_to_row(h: &FakeHead) -> DatabaseRow {
    let none_str: Option<String> = None;
    let none_ts: Option<DateTime<Utc>> = None;
    DatabaseRow::fixture(vec![
        FixtureColumn::new("correlation_id", Type::UUID, &h.correlation_id),
        FixtureColumn::new(
            "parent_correlation_id",
            Type::UUID,
            &h.parent_correlation_id,
        ),
        FixtureColumn::new("owner_id", Type::TEXT, &h.owner_id),
        FixtureColumn::new("project_alias", Type::TEXT, &h.project_alias),
        FixtureColumn::new("lifecycle_kind", Type::TEXT, &h.lifecycle_kind),
        FixtureColumn::new("visibility_boundary", Type::TEXT, &h.visibility_boundary),
        FixtureColumn::new("current_stage", Type::TEXT, &h.current_stage),
        FixtureColumn::new("status", Type::TEXT, &h.status),
        FixtureColumn::new("assigned_queue", Type::TEXT, &h.assigned_queue),
        FixtureColumn::new("lease_holder", Type::TEXT, &h.lease_holder),
        FixtureColumn::new("lease_token", Type::UUID, &h.lease_token),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &h.lease_expires_at),
        FixtureColumn::new("version", Type::INT8, &h.version),
        FixtureColumn::new("last_seq", Type::INT8, &h.last_seq),
        FixtureColumn::new("policy_digest", Type::TEXT, &none_str),
        FixtureColumn::new("overview", Type::JSONB, &h.overview),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &h.ts),
        FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &h.ts),
        FixtureColumn::new("completed_at", Type::TIMESTAMPTZ, &none_ts),
    ])
}

#[derive(Clone, Default)]
pub(super) struct Round3CommittedState {
    pub(super) attempt_leases: BTreeMap<Uuid, DateTime<Utc>>,
    pub(super) review_leases: BTreeMap<Uuid, DateTime<Utc>>,
    pub(super) review_workers: BTreeMap<Uuid, String>,
    pub(super) heads: BTreeMap<Uuid, FakeHead>,
    pub(super) sub_events: Vec<FakeSubEvent>,
    pub(super) lease_expiry_writes: Vec<(Uuid, Option<DateTime<Utc>>)>,
}

#[derive(Default)]
pub(super) struct Round3Sql {
    pub(super) committed: Mutex<Round3CommittedState>,
    pub(super) interleave_attempt_renewal: Mutex<Option<(Uuid, DateTime<Utc>)>>,
    pub(super) interleave_review_renewal: Mutex<Option<(Uuid, DateTime<Utc>)>>,
    pub(super) next_publish_receipt: Mutex<Option<Value>>,
    pub(super) next_review_finish_receipt: Mutex<Option<Value>>,
    pub(super) tx_modes: Mutex<Vec<TransactionMode>>,
}

pub(super) struct Round3TxHandle<'a> {
    db: &'a Round3Sql,
    mode: TransactionMode,
    working: Round3CommittedState,
    snapshot_attempt_leases: BTreeMap<Uuid, DateTime<Utc>>,
    snapshot_review_leases: BTreeMap<Uuid, DateTime<Utc>>,
}

impl<'a> Round3TxHandle<'a> {
    pub(super) fn begin(db: &'a Round3Sql, mode: TransactionMode) -> Self {
        let snap = db.committed.lock().unwrap().clone();
        let snapshot_attempt_leases = snap.attempt_leases.clone();
        let snapshot_review_leases = snap.review_leases.clone();
        Self {
            db,
            mode,
            working: snap,
            snapshot_attempt_leases,
            snapshot_review_leases,
        }
    }

    pub(super) fn commit(self) {
        *self.db.committed.lock().unwrap() = self.working;
    }
}

struct Round3Session(Arc<Round3Sql>);

impl StatementClient for Round3Session {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let mut handle = Round3TxHandle::begin(&self.0, TransactionMode::Default);
        let res = handle.execute(stmt)?;
        handle.commit();
        Ok(res)
    }
}

impl SessionClient for Round3Session {
    fn transaction(
        &mut self,
        mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        self.0.tx_modes.lock().unwrap().push(mode);
        let mut handle = Round3TxHandle::begin(&self.0, mode);
        let outcome = {
            let mut tx = Tx::new(&mut handle);
            body(&mut tx)
        };
        if outcome.is_ok() {
            handle.commit();
        }
        outcome
    }
}

pub(super) struct Round3Provider(pub(super) Arc<Round3Sql>);

impl SessionProvider for Round3Provider {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(Round3Session(self.0.clone())))
    }
}

fn extract_dt(dbg: &str) -> Option<DateTime<Utc>> {
    let trimmed = dbg.trim().trim_matches('"');
    let inner = trimmed
        .strip_prefix("Some(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(trimmed)
        .trim_matches('"');
    DateTime::parse_from_rfc3339(inner)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn extract_uuid(dbg: &str) -> Option<Uuid> {
    let trimmed = dbg.trim().trim_matches('"');
    if let Ok(u) = Uuid::parse_str(trimmed) {
        return Some(u);
    }
    if let Some(inner) = trimmed
        .strip_prefix("Some(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return Uuid::parse_str(inner.trim_matches('"')).ok();
    }
    None
}

fn extract_str(dbg: &str) -> String {
    let trimmed = dbg.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return inner.replace("\\\"", "\"");
    }
    trimmed.to_string()
}

fn extract_opt_str(dbg: &str) -> Option<String> {
    let trimmed = dbg.trim();
    if trimmed == "None" {
        return None;
    }
    trimmed
        .strip_prefix("Some(")
        .and_then(|s| s.strip_suffix(')'))
        .map(extract_str)
}

fn extract_uuid_vec(dbg: &str) -> Vec<Uuid> {
    let trimmed = dbg.trim();
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return Vec::new();
    };
    if inner.trim().is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .filter_map(|part| extract_uuid(part.trim()))
        .collect()
}

fn extract_json_value(dbg: &str) -> Value {
    if let Ok(v) = serde_json::from_str::<Value>(dbg) {
        return v;
    }
    let stage = extract_debug_json_string(dbg, "\"stage\": String(");
    let queue = extract_debug_json_string(dbg, "\"queue\": String(");
    let holder = extract_debug_json_string(dbg, "\"holder\": String(");
    let lease_token = extract_debug_json_string(dbg, "\"lease_token\": String(");
    if let (Some(stage), Some(queue), Some(holder), Some(lease_token)) =
        (stage, queue, holder, lease_token)
    {
        let ttl = extract_debug_json_u64(dbg, "\"lease_ttl_secs\": Number(").unwrap_or(60);
        return json!({
            "stage": stage,
            "queue": queue,
            "holder": holder,
            "lease_token": lease_token,
            "lease_ttl_secs": ttl,
        });
    }
    json!({})
}

fn extract_debug_json_string(dbg: &str, needle: &str) -> Option<String> {
    let start = dbg.find(needle)? + needle.len();
    let rest = &dbg[start..];
    let after_quote = rest.strip_prefix('"')?;
    let end = after_quote.find("\")")?;
    Some(after_quote[..end].to_string())
}

fn extract_debug_json_u64(dbg: &str, needle: &str) -> Option<u64> {
    let start = dbg.find(needle)? + needle.len();
    let rest = &dbg[start..];
    let end = rest.find(')')?;
    rest[..end].trim().parse().ok()
}

impl StatementClient for Round3TxHandle<'_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let sql = stmt.sql;
        let params: Vec<String> = stmt.parameters.iter().map(|p| format!("{p:?}")).collect();
        let reply = |rows: Vec<DatabaseRow>| -> StatementResult {
            if stmt.kind == StatementKind::OptionalRow {
                StatementResult::OptionalRow(rows.into_iter().next())
            } else {
                StatementResult::Rows(rows)
            }
        };

        if sql.contains("set_config")
            || sql.contains("pg_advisory_xact_lock")
            || sql.contains("INSERT INTO forge_kernel.artifacts")
            || sql.contains("INSERT INTO forge_kernel.outbox")
        {
            return Ok(StatementResult::Affected(1));
        }

        if sql.contains("to_regprocedure") {
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "exists",
                Type::BOOL,
                &true,
            )])]));
        }

        if sql.contains("FROM forge_agent.coding_tasks") && sql.contains("pinned_recipe") {
            return Ok(reply(vec![]));
        }

        if sql.contains("forge_coding_worker_api.publish") {
            let attempt_id = extract_uuid(&params[0]).unwrap();
            if let Some((target_id, renewed_exp)) =
                self.db.interleave_attempt_renewal.lock().unwrap().take()
            {
                if target_id == attempt_id {
                    self.db
                        .committed
                        .lock()
                        .unwrap()
                        .attempt_leases
                        .insert(attempt_id, renewed_exp);
                    if self.mode == TransactionMode::RepeatableRead
                        && self.snapshot_attempt_leases.get(&attempt_id) != Some(&renewed_exp)
                    {
                        return Err(AdapterError::OutcomeConflict(
                            "could not serialize access due to concurrent update".into(),
                        ));
                    }
                    self.working.attempt_leases.insert(attempt_id, renewed_exp);
                }
            }
            self.working.attempt_leases.remove(&attempt_id);
            let val = self.db.next_publish_receipt.lock().unwrap().clone();
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "publish",
                Type::JSONB,
                &val,
            )])]));
        }

        if sql.contains("forge_coding_reconciler_api.review_finish") {
            let review_id = extract_uuid(&params[0]).unwrap();
            if let Some((target_id, renewed_exp)) =
                self.db.interleave_review_renewal.lock().unwrap().take()
            {
                if target_id == review_id {
                    self.db
                        .committed
                        .lock()
                        .unwrap()
                        .review_leases
                        .insert(review_id, renewed_exp);
                    if self.mode == TransactionMode::RepeatableRead
                        && self.snapshot_review_leases.get(&review_id) != Some(&renewed_exp)
                    {
                        return Err(AdapterError::OutcomeConflict(
                            "could not serialize access due to concurrent update".into(),
                        ));
                    }
                    self.working.review_leases.insert(review_id, renewed_exp);
                }
            }
            self.working.review_leases.remove(&review_id);
            let val = self.db.next_review_finish_receipt.lock().unwrap().clone();
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "review_finish",
                Type::JSONB,
                &val,
            )])]));
        }

        if sql.contains("forge_coding_reconciler_api.review_renew") {
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "review_renew",
                Type::BOOL,
                &true,
            )])]));
        }

        if sql.contains("forge_coding_worker_api.renew(") {
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "renew",
                Type::BOOL,
                &true,
            )])]));
        }

        if sql.contains("FROM forge_agent.coding_attempts") && sql.contains("lease_expires_at") {
            let attempt_id = extract_uuid(&params[0]).unwrap();
            let exp_opt = self.working.attempt_leases.get(&attempt_id).copied();
            if exp_opt.is_some() {
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "lease_expires_at",
                    Type::TIMESTAMPTZ,
                    &exp_opt,
                )])]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("FROM forge_agent.coding_reviews") && sql.contains("lease_expires_at") {
            let review_id = extract_uuid(&params[0]).unwrap();
            let exp_opt = self.working.review_leases.get(&review_id).copied();
            let worker_opt = self.working.review_workers.get(&review_id).cloned();
            if exp_opt.is_some() || worker_opt.is_some() {
                return Ok(reply(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &exp_opt),
                    FixtureColumn::new("worker_id", Type::TEXT, &worker_opt),
                ])]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("FROM forge_kernel.orchestrations") && sql.contains("WHERE correlation_id")
        {
            let corr = extract_uuid(&params[0]).expect("correlation_id uuid param");
            if let Some(h) = self.working.heads.get(&corr) {
                return Ok(reply(vec![head_to_row(h)]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("INSERT INTO forge_kernel.orchestrations") {
            let corr = extract_uuid(&params[0]).unwrap();
            let parent = extract_uuid(&params[1]);
            let owner = extract_str(&params[2]);
            let project = extract_str(&params[3]);
            let kind = extract_str(&params[4]);
            let boundary = extract_str(&params[5]);
            let stage = extract_str(&params[6]);
            let status = extract_str(&params[7]);
            let assigned_queue = extract_opt_str(&params[8]);
            let head = FakeHead {
                correlation_id: corr,
                parent_correlation_id: parent,
                owner_id: owner,
                project_alias: project,
                lifecycle_kind: kind,
                visibility_boundary: boundary,
                current_stage: stage,
                status,
                assigned_queue,
                lease_holder: None,
                lease_token: None,
                lease_expires_at: None,
                version: 1,
                last_seq: 1,
                overview: json!({"seeded": true}),
                ts: Utc::now(),
            };
            self.working.heads.insert(corr, head);
            return Ok(StatementResult::Affected(1));
        }

        if sql.contains("UPDATE forge_kernel.orchestrations")
            && sql.contains("SET lease_expires_at = $1")
        {
            let next_exp = extract_dt(&params[0]).expect("lease_expires_at param");
            let corr = extract_uuid(&params[1]).expect("correlation_id param");
            let tok = extract_uuid(&params[2]).expect("lease_token param");
            if let Some(h) = self.working.heads.get_mut(&corr) {
                if h.status == "leased" && h.lease_token == Some(tok) {
                    h.lease_expires_at = Some(next_exp);
                    self.working
                        .lease_expiry_writes
                        .push((corr, Some(next_exp)));
                    return Ok(reply(vec![head_to_row(h)]));
                }
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("UPDATE forge_kernel.orchestrations") {
            let updates_lease_exp = sql.contains("lease_expires_at = $6");
            let corr_idx = if updates_lease_exp { 11 } else { 10 };
            let corr = extract_uuid(&params[corr_idx]).unwrap();
            if let Some(h) = self.working.heads.get_mut(&corr) {
                h.current_stage = extract_str(&params[0]);
                h.status = extract_str(&params[1]);
                h.assigned_queue = extract_opt_str(&params[2]);
                h.lease_holder = extract_opt_str(&params[3]);
                h.lease_token = extract_uuid(&params[4]);
                if updates_lease_exp {
                    let exp = extract_dt(&params[5]);
                    h.lease_expires_at = exp;
                    self.working.lease_expiry_writes.push((corr, exp));
                }
                h.version += 1;
                h.last_seq += 1;
                return Ok(StatementResult::Affected(1));
            }
            return Ok(StatementResult::Affected(0));
        }

        if sql.contains("FROM forge_kernel.sub_events") && sql.contains("idempotency_key = $2") {
            let corr = extract_uuid(&params[0]).unwrap();
            let idem = extract_str(&params[1]);
            let found = self
                .working
                .sub_events
                .iter()
                .find(|ev| ev.correlation_id == corr && ev.idempotency_key == idem);
            if sql.starts_with("SELECT 1 FROM forge_kernel.sub_events") {
                if found.is_some() {
                    let one = 1i32;
                    return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                        "?column?",
                        Type::INT4,
                        &one,
                    )])]));
                }
                return Ok(reply(vec![]));
            }
            if let Some(ev) = found {
                return Ok(reply(vec![ev.to_row()]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("INSERT INTO forge_kernel.sub_events") {
            let corr = extract_uuid(&params[0]).unwrap();
            let seq: i64 = params[1].trim().parse().unwrap();
            let sub_event_id = extract_uuid(&params[2]).unwrap();
            let node_role = extract_str(&params[3]);
            let node_kind = extract_str(&params[4]);
            let node_name = extract_str(&params[5]);
            let actor_id = extract_str(&params[6]);
            let idempotency_key = extract_str(&params[7]);
            let causation_ids = extract_uuid_vec(&params[8]);
            let artifact_sha256 = extract_opt_str(&params[9]);
            let payload = extract_json_value(&params[10]);
            let created_at = extract_dt(&params[11]).unwrap_or_else(Utc::now);

            if self
                .working
                .sub_events
                .iter()
                .any(|ev| ev.sub_event_id == sub_event_id)
            {
                return Err(AdapterError::OutcomeConflict(format!(
                    "duplicate key value violates unique constraint \"sub_events_sub_event_id_key\": {sub_event_id}"
                )));
            }
            if self
                .working
                .sub_events
                .iter()
                .any(|ev| ev.correlation_id == corr && ev.idempotency_key == idempotency_key)
            {
                return Err(AdapterError::OutcomeConflict(format!(
                    "duplicate key value violates unique constraint \"sub_events_correlation_id_idempotency_key_key\": {idempotency_key}"
                )));
            }
            self.working.sub_events.push(FakeSubEvent {
                correlation_id: corr,
                seq,
                sub_event_id,
                node_role,
                node_kind,
                node_name,
                actor_id,
                idempotency_key,
                causation_ids,
                artifact_sha256,
                payload,
                created_at,
            });
            return Ok(StatementResult::Affected(1));
        }

        Ok(StatementResult::Affected(1))
    }
}
