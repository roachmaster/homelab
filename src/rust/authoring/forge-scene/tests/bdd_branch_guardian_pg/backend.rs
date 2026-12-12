//! Stateful in-memory PostgreSQL `TransactionClient` backing `PgGuardianStore`
//! in offline branch BDD runs (when disposable PostgreSQL 16 is unavailable).
//!
//! Enforces internal RLS binding (`forge.kernel_owner`, `forge.kernel_boundary`)
//! before any query and executes the exact `branch_anchors`, `branch_defects`,
//! `orchestrations`, `sub_events`, `artifacts`, and `outbox` statements issued
//! by `PgGuardianStore`.

use forge_postgres::error::AdapterError;
use forge_postgres::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use forge_postgres::tx::Tx;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::{FromSql, ToSql, Type};
use uuid::Uuid;

#[derive(Clone)]
struct AnchorRow {
    tier: String,
    ref_name: String,
    healthy_oid: String,
    healthy_tree: String,
    epoch: i64,
    active_turn_id: Option<Uuid>,
    active_candidate_oid: Option<String>,
    last_action: String,
}

#[derive(Clone)]
struct OrchRow {
    id: Uuid,
    tier: String,
    stage: String,
    status: String,
    last_seq: i64,
    overview: Value,
}

#[derive(Clone)]
struct DefectRow {
    defect_id: Uuid,
    failed_tier: String,
    required_order: i16,
    healthy_anchor_oid: String,
    healthy_tree_sha: String,
    culprit_oid: String,
    author_agent: String,
    source_branch: String,
    repro_target: String,
    status: String,
    repair_attempts: i16,
    max_attempts: i16,
    no_progress_streak: i16,
    resolved_by_oid: Option<String>,
    excise_turn_id: Option<Uuid>,
}

#[derive(Default)]
struct MemoryPgState {
    anchors: HashMap<String, AnchorRow>,
    orchestrations: HashMap<Uuid, OrchRow>,
    defects: Vec<DefectRow>,
    outbox_subjects: Vec<String>,
    sub_events: usize,
    rls_binds: usize,
}

#[derive(Clone, Default)]
pub(super) struct StatefulPgTx(Arc<Mutex<MemoryPgState>>);

struct StatefulHandle<'a> {
    state: &'a Mutex<MemoryPgState>,
    rls_bound: bool,
}

fn decode_param<T: for<'a> FromSql<'a>>(param: &(dyn ToSql + Sync), ty: Type) -> T {
    let mut raw = Default::default();
    param.to_sql_checked(&ty, &mut raw).unwrap();
    T::from_sql(&ty, &raw).unwrap()
}

fn build_anchor_db_row(a: &AnchorRow) -> DatabaseRow {
    DatabaseRow::fixture(vec![
        FixtureColumn::new("branch_tier", Type::TEXT, &a.tier),
        FixtureColumn::new("ref_name", Type::TEXT, &a.ref_name),
        FixtureColumn::new("healthy_oid", Type::TEXT, &a.healthy_oid),
        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &a.healthy_tree),
        FixtureColumn::new("anchor_epoch", Type::INT8, &a.epoch),
        FixtureColumn::new("active_turn_id", Type::UUID, &a.active_turn_id),
        FixtureColumn::new("active_candidate_oid", Type::TEXT, &a.active_candidate_oid),
        FixtureColumn::new("last_action", Type::TEXT, &a.last_action),
    ])
}

impl StatementClient for StatefulHandle<'_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let sql = stmt.sql;
        let mut st = self.state.lock().unwrap();
        if sql.contains("set_config('forge.kernel_owner'") {
            self.rls_bound = true;
            st.rls_binds += 1;
            return Ok(StatementResult::Affected(1));
        }
        assert!(self.rls_bound, "SQL executed without internal RLS: {sql}");

        if sql.starts_with("INSERT INTO forge_kernel.branch_anchors") {
            let tier: String = decode_param(stmt.parameters[2], Type::TEXT);
            let ref_name: String = decode_param(stmt.parameters[3], Type::TEXT);
            let oid: String = decode_param(stmt.parameters[4], Type::TEXT);
            let tree: String = decode_param(stmt.parameters[5], Type::TEXT);
            st.anchors.entry(tier.clone()).or_insert(AnchorRow {
                tier,
                ref_name,
                healthy_oid: oid,
                healthy_tree: tree,
                epoch: 1,
                active_turn_id: None,
                active_candidate_oid: None,
                last_action: "initialized".into(),
            });
            return Ok(StatementResult::Affected(1));
        }
        if sql.contains("FROM forge_kernel.branch_anchors") {
            let tier: String = decode_param(stmt.parameters[2], Type::TEXT);
            let rows = st
                .anchors
                .get(&tier)
                .map(build_anchor_db_row)
                .into_iter()
                .collect();
            return Ok(StatementResult::Rows(rows));
        }
        if sql.starts_with("INSERT INTO forge_kernel.artifacts") {
            return Ok(StatementResult::Affected(1));
        }
        if sql.starts_with("INSERT INTO forge_kernel.orchestrations") {
            let id: Uuid = decode_param(stmt.parameters[0], Type::UUID);
            let overview: Value = decode_param(stmt.parameters[3], Type::JSONB);
            let tier = overview["tier"].as_str().unwrap().to_owned();
            st.orchestrations.insert(
                id,
                OrchRow {
                    id,
                    tier,
                    stage: "claimed".into(),
                    status: "blocked".into(),
                    last_seq: 1,
                    overview,
                },
            );
            return Ok(StatementResult::Affected(1));
        }
        if sql.starts_with("INSERT INTO forge_kernel.sub_events") {
            st.sub_events += 1;
            return Ok(StatementResult::Affected(1));
        }
        if sql.starts_with("INSERT INTO forge_kernel.outbox") {
            st.outbox_subjects
                .push(decode_param(stmt.parameters[4], Type::TEXT));
            return Ok(StatementResult::Affected(1));
        }
        if sql.starts_with("UPDATE forge_kernel.branch_anchors") {
            if sql.contains("SET active_turn_id = $1") {
                let turn_id: Uuid = decode_param(stmt.parameters[0], Type::UUID);
                let cand_oid: String = decode_param(stmt.parameters[1], Type::TEXT);
                let tier: String = decode_param(stmt.parameters[4], Type::TEXT);
                let a = st.anchors.get_mut(&tier).unwrap();
                a.active_turn_id = Some(turn_id);
                a.active_candidate_oid = Some(cand_oid);
                return Ok(StatementResult::Affected(1));
            }
            if sql.contains("SET active_turn_id = NULL") {
                let tier: String = decode_param(stmt.parameters[2], Type::TEXT);
                let turn_id: Uuid = decode_param(stmt.parameters[3], Type::UUID);
                let a = st.anchors.get_mut(&tier).unwrap();
                if a.active_turn_id == Some(turn_id) {
                    a.active_turn_id = None;
                    a.active_candidate_oid = None;
                    return Ok(StatementResult::Affected(1));
                }
                return Ok(StatementResult::Affected(0));
            }
            let oid: String = decode_param(stmt.parameters[0], Type::TEXT);
            let tree: String = decode_param(stmt.parameters[1], Type::TEXT);
            let action: String = decode_param(stmt.parameters[2], Type::TEXT);
            let tier: String = decode_param(stmt.parameters[5], Type::TEXT);
            let turn_id: Uuid = decode_param(stmt.parameters[6], Type::UUID);
            let a = st.anchors.get_mut(&tier).unwrap();
            if a.active_turn_id == Some(turn_id) {
                if a.healthy_oid != oid {
                    a.epoch += 1;
                }
                a.healthy_oid = oid;
                a.healthy_tree = tree;
                a.active_turn_id = None;
                a.active_candidate_oid = None;
                a.last_action = action;
                return Ok(StatementResult::Affected(1));
            }
            return Ok(StatementResult::Affected(0));
        }
        if sql.contains("SELECT last_seq, overview->>'tier'") {
            let id: Uuid = decode_param(stmt.parameters[1], Type::UUID);
            let rows = st
                .orchestrations
                .get(&id)
                .map(|o| {
                    let tier_opt = Some(o.tier.clone());
                    DatabaseRow::fixture(vec![
                        FixtureColumn::new("last_seq", Type::INT8, &o.last_seq),
                        FixtureColumn::new("tier", Type::TEXT, &tier_opt),
                    ])
                })
                .into_iter()
                .collect();
            return Ok(StatementResult::Rows(rows));
        }
        if sql.starts_with("UPDATE forge_kernel.orchestrations") {
            let stage: String = decode_param(stmt.parameters[0], Type::TEXT);
            let status: String = decode_param(stmt.parameters[1], Type::TEXT);
            let seq: i64 = decode_param(stmt.parameters[2], Type::INT8);
            let overview: Value = decode_param(stmt.parameters[3], Type::JSONB);
            let id: Uuid = decode_param(stmt.parameters[5], Type::UUID);
            let o = st.orchestrations.get_mut(&id).unwrap();
            o.stage = stage;
            o.status = status;
            o.last_seq = seq;
            o.overview = overview;
            return Ok(StatementResult::Affected(1));
        }
        if sql.contains("SELECT overview->>'author', overview->>'source_branch'") {
            let oid: String = decode_param(stmt.parameters[2], Type::TEXT);
            let found = st.orchestrations.values().find(|o| {
                o.tier == "main"
                    && o.stage == "promoted"
                    && o.status == "succeeded"
                    && o.overview["promoted_oid"].as_str() == Some(oid.as_str())
            });
            let rows = found
                .map(|o| {
                    let author = o.overview["author"].as_str().map(str::to_owned);
                    let branch = o.overview["source_branch"].as_str().map(str::to_owned);
                    DatabaseRow::fixture(vec![
                        FixtureColumn::new("author", Type::TEXT, &author),
                        FixtureColumn::new("source_branch", Type::TEXT, &branch),
                    ])
                })
                .into_iter()
                .collect();
            return Ok(StatementResult::Rows(rows));
        }
        if sql.contains("SELECT correlation_id, overview->>'promoted_oid'") {
            let oid: String = decode_param(stmt.parameters[2], Type::TEXT);
            let found = st.orchestrations.values().find(|o| {
                o.tier == "rc"
                    && o.stage == "promoted"
                    && o.status == "succeeded"
                    && o.overview["promoted_oid"].as_str() == Some(oid.as_str())
            });
            let rows = found
                .map(|o| {
                    let p_oid = o.overview["promoted_oid"].as_str().map(str::to_owned);
                    let p_tree = o.overview["promoted_tree"].as_str().map(str::to_owned);
                    DatabaseRow::fixture(vec![
                        FixtureColumn::new("correlation_id", Type::UUID, &o.id),
                        FixtureColumn::new("promoted_oid", Type::TEXT, &p_oid),
                        FixtureColumn::new("promoted_tree", Type::TEXT, &p_tree),
                    ])
                })
                .into_iter()
                .collect();
            return Ok(StatementResult::Rows(rows));
        }
        if sql.starts_with("INSERT INTO forge_kernel.branch_defects") {
            let row = DefectRow {
                defect_id: decode_param(stmt.parameters[0], Type::UUID),
                failed_tier: decode_param(stmt.parameters[4], Type::TEXT),
                required_order: decode_param(stmt.parameters[5], Type::INT2),
                healthy_anchor_oid: decode_param(stmt.parameters[6], Type::TEXT),
                healthy_tree_sha: decode_param(stmt.parameters[7], Type::TEXT),
                culprit_oid: decode_param(stmt.parameters[8], Type::TEXT),
                author_agent: decode_param(stmt.parameters[9], Type::TEXT),
                source_branch: decode_param(stmt.parameters[10], Type::TEXT),
                repro_target: decode_param(stmt.parameters[11], Type::TEXT),
                status: "open".into(),
                repair_attempts: 0,
                max_attempts: 3,
                no_progress_streak: 0,
                resolved_by_oid: None,
                excise_turn_id: None,
            };
            st.defects.push(row);
            return Ok(StatementResult::Affected(1));
        }
        if sql.contains("SELECT author_agent, source_branch, healthy_anchor_oid") {
            let culprit: String = decode_param(stmt.parameters[2], Type::TEXT);
            let rows = st
                .defects
                .iter()
                .find(|d| d.failed_tier == "rc" && d.culprit_oid == culprit)
                .map(|d| {
                    DatabaseRow::fixture(vec![
                        FixtureColumn::new("author_agent", Type::TEXT, &d.author_agent),
                        FixtureColumn::new("source_branch", Type::TEXT, &d.source_branch),
                        FixtureColumn::new("healthy_anchor_oid", Type::TEXT, &d.healthy_anchor_oid),
                        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &d.healthy_tree_sha),
                    ])
                })
                .into_iter()
                .collect();
            return Ok(StatementResult::Rows(rows));
        }
        if sql.contains("SELECT defect_id, required_order, repair_attempts") {
            let branch: String = decode_param(stmt.parameters[2], Type::TEXT);
            let rows = st
                .defects
                .iter()
                .filter(|d| {
                    d.source_branch == branch
                        && matches!(
                            d.status.as_str(),
                            "open" | "claimed" | "verifying_high_order" | "unclaimed_pool"
                        )
                })
                .max_by_key(|d| d.required_order)
                .map(|d| {
                    DatabaseRow::fixture(vec![
                        FixtureColumn::new("defect_id", Type::UUID, &d.defect_id),
                        FixtureColumn::new("required_order", Type::INT2, &d.required_order),
                        FixtureColumn::new("repair_attempts", Type::INT2, &d.repair_attempts),
                        FixtureColumn::new("max_attempts", Type::INT2, &d.max_attempts),
                        FixtureColumn::new("culprit_oid", Type::TEXT, &d.culprit_oid),
                        FixtureColumn::new("repro_target", Type::TEXT, &d.repro_target),
                    ])
                })
                .into_iter()
                .collect();
            return Ok(StatementResult::Rows(rows));
        }
        if sql.starts_with("UPDATE forge_kernel.branch_defects") {
            if sql.contains("SET excise_turn_id = $1") {
                let turn_id: Uuid = decode_param(stmt.parameters[0], Type::UUID);
                let culprit: String = decode_param(stmt.parameters[3], Type::TEXT);
                for d in &mut st.defects {
                    if d.failed_tier == "rc" && d.culprit_oid == culprit {
                        d.excise_turn_id = Some(turn_id);
                    }
                }
                return Ok(StatementResult::Affected(1));
            }
            if sql.contains("SET status = 'resolved'") {
                let resolved_oid: String = decode_param(stmt.parameters[0], Type::TEXT);
                let defect_id: Uuid = decode_param(stmt.parameters[2], Type::UUID);
                for d in &mut st.defects {
                    if d.defect_id == defect_id {
                        d.status = "resolved".into();
                        d.resolved_by_oid = Some(resolved_oid.clone());
                    }
                }
                return Ok(StatementResult::Affected(1));
            }
            if sql.contains("SET status = $1") {
                let next_status: String = decode_param(stmt.parameters[0], Type::TEXT);
                let next_attempts: i16 = decode_param(stmt.parameters[2], Type::INT2);
                let next_no_progress: i16 = decode_param(stmt.parameters[3], Type::INT2);
                let defect_id: Uuid = decode_param(stmt.parameters[6], Type::UUID);
                for d in &mut st.defects {
                    if d.defect_id == defect_id {
                        d.status = next_status.clone();
                        d.repair_attempts = next_attempts;
                        d.no_progress_streak = next_no_progress;
                    }
                }
                return Ok(StatementResult::Affected(1));
            }
        }
        panic!("unhandled PgGuardianStore SQL in BDD backend: {sql}");
    }
}

impl TransactionClient for StatefulPgTx {
    fn execute(
        &self,
        _mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut handle = StatefulHandle {
            state: &self.0,
            rls_bound: false,
        };
        let mut tx = Tx::new(&mut handle);
        body(&mut tx)
    }
}
