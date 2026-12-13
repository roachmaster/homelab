//! Scripted-transaction unit tests for `PgWorkQueueStore` 0090 DORA-5 and TOC
//! telemetry view reads (`dora_metrics_v`, `toc_wip_aging_v`,
//! `toc_authorization_gate_summary_v`, `toc_authorization_gate_dwell_v`,
//! `defect_escape_distribution_v`).

use super::work_queue::PgWorkQueueStore;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use chrono::{DateTime, Utc};
use forge_core::io_client::IoClient;
use forge_work::kernel::VisibilityBoundary;
use forge_work::work_queue::{
    DoraMetricsQuery, TocTelemetryQuery, WorkQueueError, WorkQueueRequest, WorkQueueResponse,
    WorkState,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

struct ScriptedTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    sqls: Mutex<Vec<String>>,
    commits: Mutex<Vec<bool>>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
            commits: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.replies.lock().unwrap().push_back(reply);
    }

    fn recorded_sqls(&self) -> Vec<String> {
        self.sqls.lock().unwrap().clone()
    }
}

struct Handle<'a>(&'a ScriptedTx);

impl StatementClient for Handle<'_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        self.0.sqls.lock().unwrap().push(stmt.sql.to_owned());
        self.0
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected SQL in ScriptedTx: {}", stmt.sql))
    }
}

impl TransactionClient for ScriptedTx {
    fn execute(
        &self,
        _mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut handle = Handle(self);
        let mut tx = Tx::new(&mut handle);
        let result = body(&mut tx);
        self.commits.lock().unwrap().push(result.is_ok());
        result
    }
}

#[test]
fn pg_work_queue_reads_0090_dora_and_toc_views_with_rls_and_decodes_rows() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();

    // 1. Populated DORA-5 row
    let dep_count: i64 = 2;
    let span: f64 = 1.0;
    let freq: f64 = 2.0;
    let lt_avg: Option<f64> = Some(90.0);
    let lt_p50: Option<f64> = Some(90.0);
    let fail_count: i64 = 1;
    let cfr: Option<f64> = Some(50.0);
    let rec_count: i64 = 1;
    let rec_avg: Option<f64> = Some(240.0);
    let rec_p50: Option<f64> = Some(240.0);
    let rework_count: i64 = 2;
    let rework_pct: Option<f64> = Some(100.0);

    scripted.push(Ok(StatementResult::Affected(1))); // RLS set_config
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("deployment_count", Type::INT8, &dep_count),
        FixtureColumn::new("active_span_days", Type::FLOAT8, &span),
        FixtureColumn::new("deployment_frequency_per_day", Type::FLOAT8, &freq),
        FixtureColumn::new("lead_time_seconds_avg", Type::FLOAT8, &lt_avg),
        FixtureColumn::new("lead_time_seconds_p50", Type::FLOAT8, &lt_p50),
        FixtureColumn::new("failed_deployment_count", Type::INT8, &fail_count),
        FixtureColumn::new("change_fail_percentage", Type::FLOAT8, &cfr),
        FixtureColumn::new("recovered_failure_count", Type::INT8, &rec_count),
        FixtureColumn::new(
            "failed_deployment_recovery_seconds_avg",
            Type::FLOAT8,
            &rec_avg,
        ),
        FixtureColumn::new(
            "failed_deployment_recovery_seconds_p50",
            Type::FLOAT8,
            &rec_p50,
        ),
        FixtureColumn::new("rework_deployment_count", Type::INT8, &rework_count),
        FixtureColumn::new(
            "deployment_rework_rate_percentage",
            Type::FLOAT8,
            &rework_pct,
        ),
    ])])));

    let WorkQueueResponse::DoraMetrics(dora) = store
        .execute(WorkQueueRequest::ReadDoraMetrics(DoraMetricsQuery::new(
            "homelab",
        )))
        .unwrap()
    else {
        panic!("expected DoraMetrics");
    };
    assert_eq!(dora.deployment_count, 2);
    assert_eq!(dora.change_fail_percentage, Some(50.0));
    assert_eq!(dora.failed_deployment_recovery_seconds_p50, Some(240.0));

    // 2. Populated TOC WIP aging + authorization-gate summary/dwell + defect escapes
    let ts = DateTime::from_timestamp_millis(1_797_100_000_000).unwrap();
    let state_s = "stage3_rc".to_owned();
    let wip_cnt: i64 = 1;
    let dwell: f64 = 45.0;
    let total_g: i64 = 2;
    let open_g: i64 = 1;
    let resolved_g: i64 = 1;
    let total_dwell: f64 = 130.0;
    let avg_dwell: Option<f64> = Some(65.0);
    let max_dwell: Option<f64> = Some(100.0);
    let p95_dwell: Option<f64> = Some(96.5);
    let dec_id = Uuid::new_v4();
    let wi_id = Uuid::new_v4();
    let trans = "stage3_rc->stage4_qa".to_owned();
    let rule = "gate.release".to_owned();
    let pver = "sdlc-v1".to_owned();
    let resolved_at: Option<DateTime<Utc>> = None;
    let is_open = true;
    let gate_dwell: f64 = 100.0;
    let exp_stage = "stage1_verify".to_owned();
    let caught_stage = "stage4_qa".to_owned();
    let code = "GOV-03".to_owned();
    let cat = "GOV".to_owned();
    let def_cnt: i64 = 1;
    let esc_cnt: i64 = 1;

    scripted.push(Ok(StatementResult::Affected(1))); // RLS set_config
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("work_state", Type::TEXT, &state_s),
        FixtureColumn::new("wip_count", Type::INT8, &wip_cnt),
        FixtureColumn::new("min_dwell_seconds", Type::FLOAT8, &dwell),
        FixtureColumn::new("avg_dwell_seconds", Type::FLOAT8, &dwell),
        FixtureColumn::new("max_dwell_seconds", Type::FLOAT8, &dwell),
        FixtureColumn::new("p95_dwell_seconds", Type::FLOAT8, &dwell),
        FixtureColumn::new("oldest_entered_at", Type::TIMESTAMPTZ, &ts),
    ])])));
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("total_gate_decisions", Type::INT8, &total_g),
        FixtureColumn::new("open_gate_decisions", Type::INT8, &open_g),
        FixtureColumn::new("resolved_gate_decisions", Type::INT8, &resolved_g),
        FixtureColumn::new("total_wait_dwell_seconds", Type::FLOAT8, &total_dwell),
        FixtureColumn::new("avg_wait_dwell_seconds", Type::FLOAT8, &avg_dwell),
        FixtureColumn::new("max_wait_dwell_seconds", Type::FLOAT8, &max_dwell),
        FixtureColumn::new("p95_wait_dwell_seconds", Type::FLOAT8, &p95_dwell),
    ])])));
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("decision_id", Type::UUID, &dec_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("work_item_id", Type::UUID, &wi_id),
        FixtureColumn::new("transition", Type::TEXT, &trans),
        FixtureColumn::new("rule_id", Type::TEXT, &rule),
        FixtureColumn::new("policy_version", Type::TEXT, &pver),
        FixtureColumn::new("blocked_at", Type::TIMESTAMPTZ, &ts),
        FixtureColumn::new("resolved_at", Type::TIMESTAMPTZ, &resolved_at),
        FixtureColumn::new("is_open", Type::BOOL, &is_open),
        FixtureColumn::new("wait_dwell_seconds", Type::FLOAT8, &gate_dwell),
    ])])));
    scripted.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("expected_catch_stage", Type::TEXT, &exp_stage),
        FixtureColumn::new("caught_at_stage", Type::TEXT, &caught_stage),
        FixtureColumn::new("defect_code", Type::TEXT, &code),
        FixtureColumn::new("defect_category", Type::TEXT, &cat),
        FixtureColumn::new("defect_count", Type::INT8, &def_cnt),
        FixtureColumn::new("escaped_count", Type::INT8, &esc_cnt),
    ])])));

    let WorkQueueResponse::TocTelemetry(toc) = store
        .execute(WorkQueueRequest::ReadTocTelemetry(TocTelemetryQuery::new(
            "homelab",
            false,
            1_797_100_100_000,
        )))
        .unwrap()
    else {
        panic!("expected TocTelemetry");
    };
    assert_eq!(toc.wip_aging.len(), 1);
    assert_eq!(toc.wip_aging[0].work_state, WorkState::Stage3Rc);
    assert_eq!(toc.authorization_gate_summary.total_gate_decisions, 2);
    assert_eq!(toc.authorization_gate_summary.open_gate_decisions, 1);
    assert_eq!(toc.authorization_gate_dwell.len(), 1);
    assert_eq!(toc.authorization_gate_dwell[0].decision_id, dec_id);
    assert_eq!(toc.defect_escapes.len(), 1);
    assert_eq!(toc.defect_escapes[0].defect_code, "GOV-03");

    let sqls = scripted.recorded_sqls();
    assert!(sqls
        .iter()
        .any(|s| s.contains("forge_kernel.dora_metrics_v")));
    assert!(sqls
        .iter()
        .any(|s| s.contains("forge_kernel.toc_wip_aging_v")));
    assert!(sqls
        .iter()
        .any(|s| s.contains("forge_kernel.toc_authorization_gate_summary_v")));
    assert!(sqls
        .iter()
        .any(|s| s.contains("forge_kernel.toc_authorization_gate_dwell_v")));
    assert!(sqls
        .iter()
        .any(|s| s.contains("forge_kernel.defect_escape_distribution_v")));
}

#[test]
fn pg_work_queue_rejects_invalid_project_alias_before_opening_telemetry_tx() {
    let scripted = Arc::new(ScriptedTx::new());
    let store = PgWorkQueueStore::with_transactions(
        "mission-control",
        VisibilityBoundary::Internal,
        scripted.clone(),
    );

    let err = store
        .execute(WorkQueueRequest::ReadDoraMetrics(DoraMetricsQuery::new(
            "../bad project",
        )))
        .unwrap_err();
    assert!(matches!(err, WorkQueueError::Validation(_)));
    assert!(scripted.recorded_sqls().is_empty());

    let err = store
        .execute(WorkQueueRequest::ReadTocTelemetry(TocTelemetryQuery::new(
            "../bad project",
            true,
            1_797_100_100_000,
        )))
        .unwrap_err();
    assert!(matches!(err, WorkQueueError::Validation(_)));
    assert!(scripted.recorded_sqls().is_empty());
}
