#![cfg(feature = "test-doubles")]
//! Q17 Slice 2 scripted behavioral tests for `forge-postgres`:
//! - `task/proxy` (`OperationPlan::prepare`, `Proxy` with `register_proxy_with` + mock `ProxyQuery`)
//! - `dao/branch_guardian.rs` and `dao/branch_guardian_settle.rs` (`PgGuardianStore` via `ScriptedTx`)

use chrono::{DateTime, Utc};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use forge_postgres::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementResult, TransactionBody,
    TransactionClient, TransactionMode,
};
use forge_postgres::proxy::{
    register_proxy_with, OperationPlan, Proxy, ProxyCommand, ProxyConfig, ProxyError, ProxyQuery,
    ProxyRows,
};
use forge_postgres::{AdapterError, PgGuardianStore, Tx};
use forge_work::branch_guardian::dlq::{DefectStatus, DefectTier};
use forge_work::branch_guardian::{
    BranchGuardianConfig, BranchPublished, Decision, GateFailure, GuardianError, Notification,
    OpenDefect, RefusalReason, Revision, StoreRequest, StoreResponse, Turn, VerificationOrder,
};
use forge_work::event_delivery::{
    BranchDefectNotice, DeliveryEvent, DeliveryKind, GuardianRcPromoted, ReleaseBuildRequested,
    DELIVERY_SCHEMA_VERSION,
};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Proxy test fixture (mocked ProxyQuery IoClient; zero PG)

struct MockProxyDb {
    replies: Mutex<VecDeque<Result<ProxyRows, ProxyError>>>,
    seen: Mutex<Vec<ProxyQuery>>,
}

impl MockProxyDb {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(VecDeque::new()),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn push_rows(&self, values: Vec<Value>) {
        let mut rows = ProxyRows::default();
        for v in values {
            rows.push(v).unwrap();
        }
        self.replies.lock().unwrap().push_back(Ok(rows));
    }

    fn push_err(&self, err: ProxyError) {
        self.replies.lock().unwrap().push_back(Err(err));
    }

    fn take_queries(&self) -> Vec<ProxyQuery> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }
}

struct SharedProxyDb(Arc<MockProxyDb>);

impl IoClient for SharedProxyDb {
    type Request = ProxyQuery;
    type Response = ProxyRows;
    type Error = ProxyError;

    fn execute(&self, request: ProxyQuery) -> Result<ProxyRows, ProxyError> {
        self.0.seen.lock().unwrap().push(request);
        self.0
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted MockProxyDb reply")
    }
}

struct ProxyFixture {
    root: PathBuf,
    config: ProxyConfig,
}

impl ProxyFixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("forge-q17-proxy-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let mut callers = serde_json::Map::new();
        for (i, name) in [
            "coordinator",
            "worker",
            "reconciler",
            "gpu",
            "muse",
            "operator",
        ]
        .iter()
        .enumerate()
        {
            let p = root.join(name);
            fs::write(&p, format!("{:064x}", i + 1)).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
            callers.insert((*name).to_owned(), json!({"owner": "alice", "token_file": p}));
        }
        let doc = json!({
            "db": {"host": "/nonexistent", "port": 5432, "dbname": "forge_agent"},
            "listen": {"host": "127.0.0.1", "port": 0},
            "callers": callers,
        });
        let config = ProxyConfig::parse(&doc).unwrap();
        Self { root, config }
    }

    fn build_proxy(&self, db: Arc<MockProxyDb>) -> Proxy {
        let pending = Registry::new()
            .register(register_proxy_with(self.config.clone(), SharedProxyDb(db)))
            .unwrap();
        let (_, factory) = pending.freeze().unwrap().into_factories();
        factory.create().unwrap()
    }
}

impl Drop for ProxyFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn proxy_operation_plan_readq_join_filters_orders_and_mocked_dispatch() {
    let fixture = ProxyFixture::new();
    let db = MockProxyDb::new();
    let proxy = fixture.build_proxy(db.clone());
    let coord_tok = format!("{:064x}", 1);
    let coord = proxy.authenticate(&coord_tok).unwrap();

    // ProxyError status and code coverage
    for (err, status, code) in [
        (ProxyError::Config, 500, "invalid_configuration"),
        (ProxyError::Unauthorized, 401, "unauthorized"),
        (ProxyError::Forbidden, 403, "not_allowed"),
        (ProxyError::Invalid, 400, "invalid_argument"),
        (ProxyError::Database, 503, "database_error"),
        (ProxyError::TooLarge, 413, "response_too_large"),
        (ProxyError::Busy, 503, "busy"),
        (ProxyError::Closed, 503, "closed"),
    ] {
        assert_eq!(err.status(), status);
        assert_eq!(err.code(), code);
        assert_eq!(err.to_string(), code);
    }

    // 1) readq: %% escape, IS NULL placeholder, null owner_id auto-bound, text[]/uuid[] arrays
    let wf_id = Uuid::new_v4().to_string();
    let task_id = Uuid::new_v4().to_string();
    db.push_rows(vec![json!({"count": 3})]);
    let res = proxy
        .execute(ProxyCommand {
            bearer: coord_tok.clone(),
            operation: "readq.action_source_count".into(),
            args: json!({
                "workflow_id": wf_id,
                "owner_id": Value::Null,
                "kind": Value::Null,
                "prefix": "retry"
            }),
        })
        .unwrap();
    assert_eq!(res, json!({"rows": [{"count": 3}]}));
    let q = db.take_queries().pop().unwrap();
    assert!(q.sql.starts_with("SELECT to_jsonb(q) FROM ("));
    assert!(q.sql.contains("::text IS NULL") || q.sql.contains("$3::text"));
    assert_eq!(q.params[1].as_deref(), Some("alice"));
    assert!(q.audit.is_none());

    // readq with mismatched owner_id -> Forbidden (zero DB call)
    assert_eq!(
        OperationPlan::prepare(
            coord,
            "readq.action_source_count",
            &json!({"workflow_id": wf_id, "owner_id": "bob", "prefix": "retry"})
        )
        .unwrap_err(),
        ProxyError::Forbidden
    );

    // readq with text[] array (attempts_leased) and uuid[] array (candidate_commits_for_tasks)
    db.push_rows(vec![json!({"attempt_id": task_id})]);
    let leased = proxy
        .operation(
            coord,
            "readq.attempts_leased",
            &json!({
                "owner_id": "alice",
                "profiles": ["agy-primary", "codex-primary"],
                "now": "2026-12-14T06:00:00Z"
            }),
        )
        .unwrap();
    assert_eq!(leased["rows"].as_array().unwrap().len(), 1);
    let q = db.take_queries().pop().unwrap();
    assert!(q.sql.contains("jsonb_array_elements_text"));

    db.push_rows(vec![]);
    proxy
        .operation(
            coord,
            "readq.candidate_commits_for_tasks",
            &json!({
                "owner_id": "alice",
                "project_alias": "homelab",
                "task_ids": [task_id, wf_id]
            }),
        )
        .unwrap();
    let q = db.take_queries().pop().unwrap();
    assert!(q.sql.contains("jsonb_array_elements_text"));
    assert!(q.sql.contains("::uuid"));

    // Invalid array / param validation branches
    assert_eq!(
        OperationPlan::prepare(
            coord,
            "readq.candidate_commits_for_tasks",
            &json!({"owner_id": "alice", "project_alias": "homelab", "task_ids": ["not-a-uuid"]})
        )
        .unwrap_err(),
        ProxyError::Invalid
    );
    assert_eq!(
        OperationPlan::prepare(
            coord,
            "readq.attempts_leased",
            &json!({"owner_id": "alice", "profiles": [null], "now": "2026-12-14T06:00:00Z"})
        )
        .unwrap_err(),
        ProxyError::Invalid
    );
    assert_eq!(
        OperationPlan::prepare(
            coord,
            "readq.action_source_count",
            &json!({"workflow_id": wf_id, "owner_id": "alice", "prefix": "p", "extra_key": 1})
        )
        .unwrap_err(),
        ProxyError::Invalid
    );
    assert_eq!(
        OperationPlan::prepare(
            coord,
            "readq.action_source_count",
            &json!({"owner_id": "alice", "prefix": "p"})
        )
        .unwrap_err(),
        ProxyError::Invalid
    );
    assert_eq!(
        OperationPlan::prepare(coord, "readq.action_source_count", &json!("not-an-object"))
            .unwrap_err(),
        ProxyError::Invalid
    );
    assert_eq!(
        OperationPlan::prepare(coord, "unknown.target", &json!({})).unwrap_err(),
        ProxyError::Forbidden
    );
    assert_eq!(
        OperationPlan::prepare(coord, &"a".repeat(260), &json!({})).unwrap_err(),
        ProxyError::Invalid
    );

    // 2) read with join-scoped table, is_null true/false, array OR filters, offset, order array, count & exists
    db.push_rows(vec![json!({"review_id": task_id})]);
    let joined = proxy
        .operation(
            coord,
            "read.forge_agent.coding_reviews",
            &json!({
                "filter": {
                    "status": ["pending", "passed"],
                    "review_id": {"is_null": false},
                    "task_id": {"is_null": true}
                },
                "limit": 25,
                "offset": 10,
                "order": [{"column": "review_id", "desc": true}, {"column": "status"}]
            }),
        )
        .unwrap();
    assert_eq!(joined["rows"].as_array().unwrap().len(), 1);
    let q = db.take_queries().pop().unwrap();
    assert!(q.sql.contains("JOIN forge_agent.coding_tasks ct"));
    assert!(q.sql.contains("t.review_id IS NOT NULL"));
    assert!(q.sql.contains("t.task_id IS NULL"));
    assert!(q.sql.contains(" OR "));
    assert!(q.sql.contains("ORDER BY t.review_id DESC,t.status ASC LIMIT 25 OFFSET 10"));

    // read.count and read.exists record responses
    db.push_rows(vec![json!({"count": 7})]);
    let cnt = proxy
        .operation(coord, "read.forge_agent.coding_reviews.count", &json!({}))
        .unwrap();
    assert_eq!(cnt, json!({"count": 7}));
    assert!(db
        .take_queries()
        .pop()
        .unwrap()
        .sql
        .starts_with("SELECT jsonb_build_object('count',count(*))"));

    db.push_rows(vec![json!({"exists": true})]);
    let ex = proxy
        .operation(coord, "read.forge_agent.coding_reviews.exists", &json!({}))
        .unwrap();
    assert_eq!(ex, json!({"exists": true}));
    assert!(db
        .take_queries()
        .pop()
        .unwrap()
        .sql
        .starts_with("SELECT jsonb_build_object('exists',EXISTS("));

    // Invalid read parameters: extra top-level key, bad filter column, empty array filter,
    // non-scalar array element, limit=0, limit>1000, offset>100000, bad order key/column
    for bad_args in [
        json!({"bogus": 1}),
        json!({"filter": {"no_such_col": "x"}}),
        json!({"filter": {"status": []}}),
        json!({"filter": {"status": [true]}}),
        json!({"filter": {"status": {"is_null": "yes"}}}),
        json!({"limit": 0}),
        json!({"limit": 1001}),
        json!({"offset": 100001}),
        json!({"order_desc": "nope"}),
        json!({"order": [{"column": "review_id", "extra": 1}]}),
        json!({"order": [{"column": "no_such_col"}]}),
        json!({"order": []}),
    ] {
        assert_eq!(
            OperationPlan::prepare(coord, "read.forge_agent.coding_reviews", &bad_args)
                .unwrap_err(),
            ProxyError::Invalid,
            "expected Invalid for {bad_args}"
        );
    }

    // 3) notify: empty args succeeds with audit + {"notified": channel}; non-empty args -> Invalid
    assert_eq!(
        OperationPlan::prepare(coord, "notify.forge_agent_jobs", &json!({"x": 1})).unwrap_err(),
        ProxyError::Invalid
    );
    db.push_rows(vec![Value::Null]);
    let notified = proxy
        .operation(coord, "notify.forge_agent_jobs", &json!({}))
        .unwrap();
    assert_eq!(notified, json!({"notified": "forge_agent_jobs"}));
    let q = db.take_queries().pop().unwrap();
    assert!(q.sql.contains("pg_notify"));
    assert!(q.audit.is_some());

    // 4) fn scalar return shapes: object, null -> {}, primitive -> {"value": v}, DB error propagation
    let rec_tok = format!("{:064x}", 3);
    let rec = proxy.authenticate(&rec_tok).unwrap();
    db.push_rows(vec![json!({"pending": 2})]);
    assert_eq!(
        proxy
            .operation(
                rec,
                "fn.forge_coding_reconciler_api.pending_reconciliations",
                &json!({})
            )
            .unwrap(),
        json!({"pending": 2})
    );
    db.push_rows(vec![Value::Null]);
    assert_eq!(
        proxy
            .operation(
                rec,
                "fn.forge_coding_reconciler_api.pending_reconciliations",
                &json!({})
            )
            .unwrap(),
        json!({})
    );
    db.push_rows(vec![json!(42)]);
    assert_eq!(
        proxy
            .operation(
                rec,
                "fn.forge_coding_reconciler_api.pending_reconciliations",
                &json!({})
            )
            .unwrap(),
        json!({"value": 42})
    );
    db.push_err(ProxyError::Database);
    assert_eq!(
        proxy
            .operation(
                rec,
                "fn.forge_coding_reconciler_api.pending_reconciliations",
                &json!({})
            )
            .unwrap_err(),
        ProxyError::Database
    );
    let _ = db.take_queries();

    // 5) shutdown closes proxy; health() is false without notifications client
    assert!(!proxy.health());
    proxy.shutdown();
    assert_eq!(
        proxy.operation(coord, "read.forge_agent.coding_tasks", &json!({})),
        Err(ProxyError::Closed)
    );
}

// ---------------------------------------------------------------------------
// ScriptedTx for PgGuardianStore (dao/branch_guardian.rs + branch_guardian_settle.rs)

struct ScriptedTx {
    replies: Mutex<VecDeque<Result<StatementResult, AdapterError>>>,
    sqls: Mutex<Vec<String>>,
}

impl ScriptedTx {
    fn new() -> Self {
        Self {
            replies: Mutex::new(VecDeque::new()),
            sqls: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, reply: Result<StatementResult, AdapterError>) {
        self.replies.lock().unwrap().push_back(reply);
    }

    fn take_sqls(&self) -> Vec<String> {
        std::mem::take(&mut *self.sqls.lock().unwrap())
    }
}

struct TxHandle<'a>(&'a ScriptedTx);

impl StatementClient for TxHandle<'_> {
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
        let mut h = TxHandle(self);
        let mut tx = Tx::new(&mut h);
        body(&mut tx)
    }
}

fn ts_now() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(1_797_000_000_000).unwrap()
}

fn anchor_row(
    tier: &str,
    ref_name: &str,
    oid: &str,
    tree: &str,
    epoch: i64,
    active_turn: Option<Uuid>,
    active_cand: Option<&str>,
    last_action: &str,
) -> DatabaseRow {
    let tier_s = tier.to_owned();
    let ref_s = ref_name.to_owned();
    let oid_s = oid.to_owned();
    let tree_s = tree.to_owned();
    let cand_s = active_cand.map(str::to_owned);
    let act_s = last_action.to_owned();
    DatabaseRow::fixture(vec![
        FixtureColumn::new("branch_tier", Type::TEXT, &tier_s),
        FixtureColumn::new("ref_name", Type::TEXT, &ref_s),
        FixtureColumn::new("healthy_oid", Type::TEXT, &oid_s),
        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &tree_s),
        FixtureColumn::new("anchor_epoch", Type::INT8, &epoch),
        FixtureColumn::new("active_turn_id", Type::UUID, &active_turn),
        FixtureColumn::new("active_candidate_oid", Type::TEXT, &cand_s),
        FixtureColumn::new("last_action", Type::TEXT, &act_s),
    ])
}

fn defect_row(defect_id: Uuid, turn_id: Uuid) -> DatabaseRow {
    let ts = ts_now();
    let owner = "mission-control".to_owned();
    let project = "homelab".to_owned();
    let failed_tier = "rc".to_owned();
    let required_order: i16 = 3;
    let anchor = "a".repeat(40);
    let tree = "1".repeat(40);
    let culprit = "b".repeat(40);
    let author = "agy".to_owned();
    let branch = "refs/heads/feature/agy".to_owned();
    let repro = "rc-smoke".to_owned();
    let summary = "rc browser check failed".to_owned();
    let artifact = "f".repeat(64);
    let status = "open".to_owned();
    let none_str: Option<String> = None;
    let none_uuid: Option<Uuid> = None;
    let none_ts: Option<DateTime<Utc>> = None;
    let attempts: i16 = 1;
    let max_attempts: i16 = 3;
    let streak: i16 = 0;
    DatabaseRow::fixture(vec![
        FixtureColumn::new("defect_id", Type::UUID, &defect_id),
        FixtureColumn::new("owner_id", Type::TEXT, &owner),
        FixtureColumn::new("project_alias", Type::TEXT, &project),
        FixtureColumn::new("guardian_turn_id", Type::UUID, &turn_id),
        FixtureColumn::new("failed_tier", Type::TEXT, &failed_tier),
        FixtureColumn::new("required_order", Type::INT2, &required_order),
        FixtureColumn::new("healthy_anchor_oid", Type::TEXT, &anchor),
        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &tree),
        FixtureColumn::new("culprit_oid", Type::TEXT, &culprit),
        FixtureColumn::new("author_agent", Type::TEXT, &author),
        FixtureColumn::new("source_branch", Type::TEXT, &branch),
        FixtureColumn::new("repro_target", Type::TEXT, &repro),
        FixtureColumn::new("failure_summary", Type::TEXT, &summary),
        FixtureColumn::new("failure_artifact_sha256", Type::TEXT, &artifact),
        FixtureColumn::new("status", Type::TEXT, &status),
        FixtureColumn::new("assigned_agent", Type::TEXT, &none_str),
        FixtureColumn::new("lease_token", Type::UUID, &none_uuid),
        FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &none_ts),
        FixtureColumn::new("repair_attempts", Type::INT2, &attempts),
        FixtureColumn::new("max_attempts", Type::INT2, &max_attempts),
        FixtureColumn::new("no_progress_streak", Type::INT2, &streak),
        FixtureColumn::new("last_attempt_tree_sha", Type::TEXT, &none_str),
        FixtureColumn::new("resolved_by_oid", Type::TEXT, &none_str),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &ts),
    ])
}

#[test]
fn pg_guardian_store_anchors_artifacts_defects_and_all_claim_tiers() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgGuardianStore::with_transactions("mission-control", "homelab", tx.clone());
    assert_eq!(store.owner_id(), "mission-control");
    assert_eq!(store.project_alias(), "homelab");

    let h_oid = "a".repeat(40);
    let h_tree = "1".repeat(40);
    let c_oid = "b".repeat(40);
    let c_tree = "2".repeat(40);
    let healthy = Revision {
        oid: h_oid.clone(),
        tree: h_tree.clone(),
    };

    // 1) initialize_anchor: invalid hex -> Contract, ok, DB error -> Port
    assert_eq!(
        store.initialize_anchor(
            BranchGuardianConfig::Main,
            &Revision {
                oid: "bad".into(),
                tree: h_tree.clone(),
            }
        ),
        Err(GuardianError::Contract)
    );
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Affected(1))); // INSERT
    store
        .initialize_anchor(BranchGuardianConfig::Main, &healthy)
        .unwrap();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Err(AdapterError::Unavailable("down".into())));
    assert_eq!(
        store.initialize_anchor(BranchGuardianConfig::Main, &healthy),
        Err(GuardianError::Port)
    );

    // 2) seed_baseline_promotion: invalid/all-zero oid -> InvalidEvent; happy path; idempotent replay
    assert_eq!(
        store.seed_baseline_promotion(BranchGuardianConfig::Rc, &"0".repeat(40)),
        Err(GuardianError::InvalidEvent)
    );
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &h_tree),
    ])])));
    tx.push(Ok(StatementResult::Affected(1))); // INSERT orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // INSERT sub_events
    store
        .seed_baseline_promotion(BranchGuardianConfig::Rc, &h_oid)
        .unwrap();

    // 3) read_anchor: Some, None, Port error
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "main",
        "refs/heads/main",
        &h_oid,
        &h_tree,
        4,
        None,
        None,
        "promoted",
    )])));
    let state = store
        .read_anchor(BranchGuardianConfig::Main)
        .unwrap()
        .unwrap();
    assert_eq!(state.anchor_epoch, 4);
    assert_eq!(state.healthy, healthy);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(store
        .read_anchor(BranchGuardianConfig::Main)
        .unwrap()
        .is_none());

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Err(AdapterError::Unavailable("pg".into())));
    assert_eq!(
        store.read_anchor(BranchGuardianConfig::Main),
        Err(GuardianError::Port)
    );

    // 4) store_artifact: bad media type -> Contract, ok returns sha256, DB error -> Port
    assert_eq!(
        store.store_artifact("", b"hello"),
        Err(GuardianError::Contract)
    );
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    let digest = store.store_artifact("text/plain", b"hello").unwrap();
    assert_eq!(digest.len(), 64);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Err(AdapterError::Unavailable("pg".into())));
    assert_eq!(
        store.store_artifact("text/plain", b"hello"),
        Err(GuardianError::Port)
    );

    // 5) read_defect: Some (exercises decode_defect_for_guardian), None, DB error
    let defect_id = Uuid::new_v4();
    let turn_id = Uuid::new_v4();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![defect_row(
        defect_id, turn_id,
    )])));
    let rec = store.read_defect(defect_id).unwrap().unwrap();
    assert_eq!(rec.defect_id, defect_id);
    assert_eq!(rec.failed_tier, DefectTier::Rc);
    assert_eq!(rec.status, DefectStatus::Open);

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert!(store.read_defect(defect_id).unwrap().is_none());

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Err(AdapterError::Unavailable("pg".into())));
    assert_eq!(store.read_defect(defect_id), Err(GuardianError::Port));

    // 6) Claim Main feature turn with open defect (required_order = 3 -> RcExternalBrowserE2e)
    let feat_ev = BranchPublished {
        repository: "homelab".into(),
        ref_name: "refs/heads/feature/agy".into(),
        before_oid: h_oid.clone(),
        after_oid: c_oid.clone(),
    };
    let req_ord: i16 = 3;
    let rep_att: i16 = 1;
    let max_att: i16 = 3;
    let repro = "rc-smoke".to_owned();
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "main",
        "refs/heads/main",
        &h_oid,
        &h_tree,
        1,
        None,
        None,
        "initialized",
    )])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("defect_id", Type::UUID, &defect_id),
        FixtureColumn::new("required_order", Type::INT2, &req_ord),
        FixtureColumn::new("repair_attempts", Type::INT2, &rep_att),
        FixtureColumn::new("max_attempts", Type::INT2, &max_att),
        FixtureColumn::new("culprit_oid", Type::TEXT, &c_oid),
        FixtureColumn::new("repro_target", Type::TEXT, &repro),
    ])])));
    tx.push(Ok(StatementResult::Affected(1))); // INSERT orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // INSERT sub_events
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE branch_anchors
    let StoreResponse::Claimed(turn) = store
        .execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Main,
            event: feat_ev.clone(),
        })
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert_eq!(turn.author, "agy");
    assert_eq!(
        turn.open_defect.as_ref().unwrap().required_order,
        VerificationOrder::RcExternalBrowserE2e
    );

    // Missing anchor -> Contract; active turn already set -> Port
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert_eq!(
        store.execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Main,
            event: feat_ev.clone(),
        }),
        Err(GuardianError::Contract)
    );
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "main",
        "refs/heads/main",
        &h_oid,
        &h_tree,
        1,
        Some(turn_id),
        Some(&c_oid),
        "initialized",
    )])));
    assert_eq!(
        store.execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Main,
            event: feat_ev,
        }),
        Err(GuardianError::Port)
    );

    // 7) Claim Main excise turn (refs/heads/main) with rc defect anchor AND with empty result; plus invalid ref
    let excise_ev = BranchPublished {
        repository: "homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: h_oid.clone(),
        after_oid: c_oid.clone(),
    };
    let agy_s = "agy".to_owned();
    let src_branch = "refs/heads/feature/agy".to_owned();
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "main",
        "refs/heads/main",
        &h_oid,
        &h_tree,
        2,
        None,
        None,
        "promoted",
    )])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("author_agent", Type::TEXT, &agy_s),
        FixtureColumn::new("source_branch", Type::TEXT, &src_branch),
        FixtureColumn::new("healthy_anchor_oid", Type::TEXT, &h_oid),
        FixtureColumn::new("healthy_tree_sha", Type::TEXT, &h_tree),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    let StoreResponse::Claimed(excise_turn) = store
        .execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Main,
            event: excise_ev,
        })
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert_eq!(excise_turn.defect_anchor, Some(healthy.clone()));

    let bad_ref_ev = BranchPublished {
        repository: "homelab".into(),
        ref_name: "refs/heads/other".into(),
        before_oid: h_oid.clone(),
        after_oid: c_oid.clone(),
    };
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "main",
        "refs/heads/main",
        &h_oid,
        &h_tree,
        2,
        None,
        None,
        "promoted",
    )])));
    assert_eq!(
        store.execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Main,
            event: bad_ref_ev,
        }),
        Err(GuardianError::InvalidEvent)
    );

    // 8) Claim Rc turn (with author row and with empty fallback -> "unclaimed")
    let rc_ev = BranchPublished {
        repository: "homelab".into(),
        ref_name: "refs/heads/main".into(),
        before_oid: h_oid.clone(),
        after_oid: c_oid.clone(),
    };
    let some_agy = Some("agy".to_owned());
    let some_branch = Some("refs/heads/feature/agy".to_owned());
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "rc",
        "refs/heads/rc",
        &h_oid,
        &h_tree,
        2,
        None,
        None,
        "promoted",
    )])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("author", Type::TEXT, &some_agy),
        FixtureColumn::new("source_branch", Type::TEXT, &some_branch),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    let StoreResponse::Claimed(rc_turn) = store
        .execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Rc,
            event: rc_ev.clone(),
        })
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert_eq!(rc_turn.author, "agy");
    assert_eq!(
        rc_turn.source_branch.as_deref(),
        Some("refs/heads/feature/agy")
    );

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "rc",
        "refs/heads/rc",
        &h_oid,
        &h_tree,
        2,
        None,
        None,
        "promoted",
    )])));
    tx.push(Ok(StatementResult::Rows(vec![])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    let StoreResponse::Claimed(rc_unclaimed) = store
        .execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Rc,
            event: rc_ev,
        })
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    assert_eq!(rc_unclaimed.author, "unclaimed");

    // 9) Claim Release turn (with valid qualifying receipt AND with no receipt)
    let rel_ev = BranchPublished {
        repository: "homelab".into(),
        ref_name: "refs/heads/rc".into(),
        before_oid: h_oid.clone(),
        after_oid: c_oid.clone(),
    };
    let some_c_oid = Some(c_oid.clone());
    let some_c_tree = Some(c_tree.clone());
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![anchor_row(
        "release",
        "refs/heads/release",
        &h_oid,
        &h_tree,
        2,
        None,
        None,
        "promoted",
    )])));
    tx.push(Ok(StatementResult::Rows(vec![DatabaseRow::fixture(vec![
        FixtureColumn::new("correlation_id", Type::UUID, &turn_id),
        FixtureColumn::new("promoted_oid", Type::TEXT, &some_c_oid),
        FixtureColumn::new("promoted_tree", Type::TEXT, &some_c_tree),
    ])])));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Affected(1)));
    let StoreResponse::Claimed(rel_turn) = store
        .execute(StoreRequest::Claim {
            config: BranchGuardianConfig::Release,
            event: rel_ev,
        })
        .unwrap()
    else {
        panic!("expected Claimed");
    };
    let qual = rel_turn.qualified.unwrap();
    assert_eq!(qual.turn_id, turn_id);
    assert_eq!(qual.candidate.oid, c_oid);
    assert_eq!(qual.candidate.tree, c_tree);
    let _ = tx.take_sqls();
}

#[test]
fn pg_guardian_store_settle_echo_promoted_quarantined_precheck_excised_refused_and_errors() {
    let tx = Arc::new(ScriptedTx::new());
    let store = PgGuardianStore::with_transactions("mission-control", "homelab", tx.clone());
    let h_oid = "a".repeat(40);
    let h_tree = "1".repeat(40);
    let c_oid = "b".repeat(40);
    let c_tree = "2".repeat(40);
    let turn_id = Uuid::new_v4();
    let defect_id = Uuid::new_v4();
    let healthy = Revision {
        oid: h_oid.clone(),
        tree: h_tree.clone(),
    };
    let promoted = Revision {
        oid: c_oid.clone(),
        tree: c_tree.clone(),
    };
    let base_event = BranchPublished {
        repository: "homelab".into(),
        ref_name: "refs/heads/feature/agy".into(),
        before_oid: h_oid.clone(),
        after_oid: c_oid.clone(),
    };
    let base_turn = Turn {
        id: turn_id,
        healthy: healthy.clone(),
        author: "agy".into(),
        source_branch: Some("refs/heads/feature/agy".into()),
        defect_anchor: None,
        qualified: None,
        open_defect: Some(OpenDefect {
            defect_id,
            required_order: VerificationOrder::RcExternalBrowserE2e,
            repair_attempts: 1,
            max_attempts: 3,
            culprit_oid: h_oid.clone(),
            repro_target: "rc-smoke".into(),
        }),
    };

    let orch_row = |tier: &str, seq: i64| -> DatabaseRow {
        let t = Some(tier.to_owned());
        DatabaseRow::fixture(vec![
            FixtureColumn::new("last_seq", Type::INT8, &seq),
            FixtureColumn::new("tier", Type::TEXT, &t),
        ])
    };

    // 1) Decision::Echo (clears active turn)
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Rows(vec![orch_row("main", 1)])));
    tx.push(Ok(StatementResult::Affected(1))); // clear_active_turn_tx
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // INSERT terminal sub_event
    assert_eq!(
        store
            .execute(StoreRequest::Settle {
                turn: base_turn.clone(),
                event: base_event.clone(),
                decision: Decision::Echo,
                notifications: vec![],
            })
            .unwrap(),
        StoreResponse::Settled
    );

    // 2) Decision::Promoted on main WITH open_defect (advances anchor + resolves defect + 2 notifications)
    let notice1_ev = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: Uuid::new_v4(),
        kind: DeliveryKind::GuardianRcPromoted(GuardianRcPromoted {
            candidate_oid: c_oid.clone(),
            candidate_tree_sha: c_tree.clone(),
            turn_id,
        }),
    };
    let notice2_ev = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: Uuid::new_v4(),
        kind: DeliveryKind::ReleaseBuildRequested(ReleaseBuildRequested {
            candidate_oid: c_oid.clone(),
            candidate_tree_sha: c_tree.clone(),
            receipt_turn_id: turn_id,
        }),
    };
    let n1 = Notification {
        stream: notice1_ev.stream(),
        subject: notice1_ev.subject(),
        payload: notice1_ev.to_payload().unwrap(),
    };
    let n2 = Notification {
        stream: notice2_ev.stream(),
        subject: notice2_ev.subject(),
        payload: notice2_ev.to_payload().unwrap(),
    };
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Rows(vec![orch_row("main", 1)])));
    tx.push(Ok(StatementResult::Affected(1))); // advance_anchor_tx
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE branch_defects resolved
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // extra stage sub_event (n1)
    tx.push(Ok(StatementResult::Affected(1))); // terminal sub_event (n2)
    tx.push(Ok(StatementResult::Affected(1))); // outbox n1
    tx.push(Ok(StatementResult::Affected(1))); // outbox n2
    assert_eq!(
        store
            .execute(StoreRequest::Settle {
                turn: base_turn.clone(),
                event: base_event.clone(),
                decision: Decision::Promoted(promoted.clone()),
                notifications: vec![n1, n2],
            })
            .unwrap(),
        StoreResponse::Settled
    );
    let sqls = tx.take_sqls();
    assert!(sqls
        .iter()
        .any(|s| s.contains("UPDATE forge_kernel.branch_defects") && s.contains("status = 'resolved'")));
    assert_eq!(
        sqls.iter()
            .filter(|s| s.contains("INSERT INTO forge_kernel.outbox"))
            .count(),
        2
    );

    // 3) Decision::Quarantined precheck on main with FORGE_DEFECTS notice
    let defect_ev = DeliveryEvent {
        schema_version: DELIVERY_SCHEMA_VERSION,
        event_id: Uuid::new_v4(),
        kind: DeliveryKind::BranchDefectNotice(BranchDefectNotice {
            tier: "rc".into(),
            target: "agy".into(),
            defect_id,
            culprit_oid: c_oid.clone(),
            candidate_oid: Some(c_oid.clone()),
            candidate_tree_sha: Some(c_tree.clone()),
            healthy_anchor_oid: h_oid.clone(),
            source_branch: "refs/heads/feature/agy".into(),
            repro_target: "rc-smoke".into(),
            failure_artifact_sha256: "f".repeat(64),
            repair_attempts: Some(1),
            attempt_remaining: 2,
            status: Some("open".into()),
        }),
    };
    let precheck_notice = Notification {
        stream: defect_ev.stream(),
        subject: defect_ev.subject(),
        payload: defect_ev.to_payload().unwrap(),
    };
    // record_precheck_failure_in_tx selects branch_defects row FOR UPDATE, then updates it
    let locked_defect = defect_row(defect_id, turn_id);
    tx.push(Ok(StatementResult::Affected(1))); // RLS
    tx.push(Ok(StatementResult::Rows(vec![orch_row("main", 1)])));
    tx.push(Ok(StatementResult::Affected(1))); // clear_active_turn_tx
    tx.push(Ok(StatementResult::Affected(1))); // record_precheck_failure_in_tx RLS
    tx.push(Ok(StatementResult::Rows(vec![locked_defect]))); // SELECT defect FOR UPDATE
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE defect precheck
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // terminal sub_event
    tx.push(Ok(StatementResult::Affected(1))); // outbox
    assert_eq!(
        store
            .execute(StoreRequest::Settle {
                turn: base_turn.clone(),
                event: base_event.clone(),
                decision: Decision::Quarantined {
                    restored: healthy.clone(),
                    failure: GateFailure {
                        repro_target: "rc-smoke".into(),
                        summary: "precheck failed".into(),
                        artifact_sha256: "f".repeat(64),
                    },
                },
                notifications: vec![precheck_notice],
            })
            .unwrap(),
        StoreResponse::Settled
    );

    // 4) Decision::Quarantined non-precheck on rc (rewinds anchor + inserts branch_defects)
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![orch_row("rc", 1)])));
    tx.push(Ok(StatementResult::Affected(1))); // advance_anchor_tx
    tx.push(Ok(StatementResult::Affected(1))); // INSERT INTO branch_defects
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // terminal sub_event
    assert_eq!(
        store
            .execute(StoreRequest::Settle {
                turn: base_turn.clone(),
                event: base_event.clone(),
                decision: Decision::Quarantined {
                    restored: healthy.clone(),
                    failure: GateFailure {
                        repro_target: "rc-smoke".into(),
                        summary: "rc failed".into(),
                        artifact_sha256: "f".repeat(64),
                    },
                },
                notifications: vec![],
            })
            .unwrap(),
        StoreResponse::Settled
    );

    // 5) Decision::Excised (advances anchor + sets excise_turn_id)
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![orch_row("main", 1)])));
    tx.push(Ok(StatementResult::Affected(1))); // advance_anchor_tx
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE branch_defects excise_turn_id
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // terminal sub_event
    assert_eq!(
        store
            .execute(StoreRequest::Settle {
                turn: base_turn.clone(),
                event: base_event.clone(),
                decision: Decision::Excised {
                    restored: healthy.clone(),
                },
                notifications: vec![],
            })
            .unwrap(),
        StoreResponse::Settled
    );

    // 6) Decision::Refused (clears active turn)
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![orch_row("release", 1)])));
    tx.push(Ok(StatementResult::Affected(1))); // clear_active_turn_tx
    tx.push(Ok(StatementResult::Affected(1))); // UPDATE orchestrations
    tx.push(Ok(StatementResult::Affected(1))); // terminal sub_event
    assert_eq!(
        store
            .execute(StoreRequest::Settle {
                turn: base_turn.clone(),
                event: base_event.clone(),
                decision: Decision::Refused {
                    reason: RefusalReason::NoQualifyingReceipt,
                },
                notifications: vec![],
            })
            .unwrap(),
        StoreResponse::Settled
    );

    // 7) Error paths: missing orchestration row -> Contract; clear_active_turn updates 0 -> Contract;
    // advance_anchor updates 0 -> Contract
    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![])));
    assert_eq!(
        store.execute(StoreRequest::Settle {
            turn: base_turn.clone(),
            event: base_event.clone(),
            decision: Decision::Echo,
            notifications: vec![],
        }),
        Err(GuardianError::Contract)
    );

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![orch_row("main", 1)])));
    tx.push(Ok(StatementResult::Affected(0)));
    assert_eq!(
        store.execute(StoreRequest::Settle {
            turn: base_turn.clone(),
            event: base_event.clone(),
            decision: Decision::Echo,
            notifications: vec![],
        }),
        Err(GuardianError::Contract)
    );

    tx.push(Ok(StatementResult::Affected(1)));
    tx.push(Ok(StatementResult::Rows(vec![orch_row("main", 1)])));
    tx.push(Ok(StatementResult::Affected(0)));
    assert_eq!(
        store.execute(StoreRequest::Settle {
            turn: base_turn,
            event: base_event,
            decision: Decision::Promoted(promoted),
            notifications: vec![],
        }),
        Err(GuardianError::Contract)
    );
}
