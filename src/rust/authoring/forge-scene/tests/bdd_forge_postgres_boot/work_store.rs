//! BDD bindings for public work admission and repair over the PostgreSQL statement port.

use super::scripted_db::{
    uuid_row, BoundParam, ExpectedStatement, ScriptedDatabase, TransactionOutcome,
    TransactionRecord,
};
use forge_core::bootstrap::Registry;
use forge_postgres::boot::{register, Config};
use forge_postgres::io_client::{DatabaseRow, FixtureColumn, TransactionMode};
use forge_postgres::PgWorkStore;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::{Actor, ActorKind, ControlOutcome, WorkError};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tokio_postgres::types::Type;
use uuid::Uuid;

#[path = "work_store/admission.rs"]
mod admission;
#[path = "work_store/repair.rs"]
mod repair;

const FEATURE: &str = include_str!("../../features/forge_postgres_work_store.feature");
const OWNER: &str = "alice";
const PROJECT: &str = "homelab";
const BASE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const RECIPE: &str = "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const TASK: Uuid = Uuid::from_u128(0x00000000_0000_4000_8000_000000000501);
const CORRELATION: Uuid = Uuid::from_u128(0x00000000_0000_4000_8000_000000000502);
const RECEIPT_EVENT: Uuid = Uuid::from_u128(0x00000000_0000_4000_8000_000000000503);

#[derive(Default)]
struct World {
    database: ScriptedDatabase,
    store: Option<PgWorkStore>,
    result: Option<Result<ControlOutcome, WorkError>>,
}

impl World {
    fn store(&self) -> Result<&PgWorkStore, String> {
        self.store
            .as_ref()
            .ok_or_else(|| "work store was not prepared".into())
    }

    fn result(&self) -> Result<&Result<ControlOutcome, WorkError>, String> {
        self.result
            .as_ref()
            .ok_or_else(|| "work command did not run".into())
    }

    fn expect(&self, statements: impl IntoIterator<Item = ExpectedStatement>) {
        self.database
            .expect_tx(TransactionMode::Default, statements);
    }

    fn verify_transaction(&self, count: &str, outcome: TransactionOutcome) -> Result<(), String> {
        self.database.verify_consumed()?;
        let statements = count.parse::<usize>().map_err(|error| error.to_string())?;
        let expected = [TransactionRecord {
            mode: TransactionMode::Default,
            outcome,
            statements,
        }];
        let actual = self.database.transactions();
        ensure(
            actual == expected
                && self.database.acquisitions_ok() == 1
                && self.database.acquisitions_err() == 0
                && self.database.total_statements() == statements,
            format!("expected transaction {expected:?}, observed {actual:?}"),
        )
    }
}

fn actor() -> Actor {
    Actor::new(ActorKind::Operator, OWNER)
}

fn scope() -> Vec<BoundParam> {
    vec![BoundParam::text(OWNER), BoundParam::text(PROJECT)]
}

fn task_scope() -> Vec<BoundParam> {
    [scope(), vec![BoundParam::Uuid(TASK)]].concat()
}

fn summary_row(status: &str, revision: i64) -> DatabaseRow {
    DatabaseRow::fixture(vec![
        FixtureColumn::new("id", Type::UUID, &TASK),
        FixtureColumn::new("correlation_id", Type::UUID, &CORRELATION),
        FixtureColumn::new("project_alias", Type::TEXT, &PROJECT),
        FixtureColumn::new("base_revision", Type::TEXT, &BASE),
        FixtureColumn::new("mode", Type::TEXT, &"implement"),
        FixtureColumn::new("agent_profile", Type::TEXT, &"codex"),
        FixtureColumn::new("recipe_digest", Type::TEXT, &RECIPE),
        FixtureColumn::new("status", Type::TEXT, &status),
        FixtureColumn::new("revision", Type::INT8, &revision),
        FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &UNIX_EPOCH),
        FixtureColumn::new("title", Type::TEXT, &"Build the worker"),
        FixtureColumn::new("workflow_required", Type::BOOL, &false),
        FixtureColumn::new("workflow_phase", Type::TEXT, &None::<&str>),
    ])
}

fn receipt_reads(status: &str, current_rev: i64, receipt_rev: i64) -> [ExpectedStatement; 2] {
    [
        ExpectedStatement::rows(
            "SELECT t.id, t.correlation_id, t.project_alias, t.base_revision, t.mode, t.agent_profile, t.recipe_digest, t.status, t.revision, t.created_at, t.title, t.workflow_required, w.phase AS workflow_phase FROM forge_agent.coding_tasks t LEFT JOIN forge_agent.coding_workflows w ON (w.owner_id, w.project_alias, w.workflow_id) = (t.owner_id, t.project_alias, t.workflow_id) WHERE t.owner_id=$1 AND t.project_alias=$2 AND t.id=$3",
            task_scope(),
            vec![summary_row(status, current_rev)],
        ),
        ExpectedStatement::rows(
            "SELECT event_id FROM forge_agent.coding_events WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND payload->>'revision' = $4 ORDER BY sequence DESC LIMIT 1",
            [task_scope(), vec![BoundParam::text(receipt_rev.to_string())]].concat(),
            vec![uuid_row("event_id", RECEIPT_EVENT)],
        ),
    ]
}

fn recipe_read(rows: Vec<DatabaseRow>) -> ExpectedStatement {
    ExpectedStatement::rows(
        "SELECT pinned_recipe FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND recipe_digest=$3 ORDER BY created_at DESC LIMIT 1",
        [scope(), vec![BoundParam::text(RECIPE)]].concat(),
        rows,
    )
}

fn steps() -> Steps<World> {
    repair::bind(admission::bind(
        Steps::new()
            .given(
                "the PostgreSQL work store can admit work for owner {} in project {}",
                |world: &mut World, args| {
                    let mut config = Config::new(&args[0]);
                    config.allowed_projects = vec![args[1].clone()];
                    config.max_pending = 2;
                    let ((), factories) = Registry::new()
                        .register(register(config).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?
                        .freeze()
                        .map_err(|e| e.to_string())?
                        .into_factories();
                    world.store = Some(
                        factories
                            .work_store
                            .create_with_transactions(Arc::new(world.database.clone())),
                    );
                    Ok(())
                },
            )
            .then(
                "the work store rejects status {} with code {}",
                |world, args| {
                    let status = args[0].parse::<u16>().map_err(|e| e.to_string())?;
                    let expected = WorkError::rejected(status, &args[1]);
                    let result = world.result()?;
                    ensure(
                        result.as_ref().err() == Some(&expected),
                        format!("expected {expected}, got {result:?}"),
                    )
                },
            )
            .then(
                "the database commits {} statements without another write or notification",
                |world, args| world.verify_transaction(&args[0], TransactionOutcome::Committed),
            )
            .then(
                "the database commits {} statements with one receipt and checkpoint notification",
                |world, args| world.verify_transaction(&args[0], TransactionOutcome::Committed),
            )
            .then(
                "the database rolls back after {} statements",
                |world, args| world.verify_transaction(&args[0], TransactionOutcome::RolledBack),
            )
            .then(
                "the work database sees no acquisitions or statements",
                |world, _| {
                    world.database.verify_consumed()?;
                    ensure(
                        world.database.acquisitions_ok() == 0
                            && world.database.acquisitions_err() == 0
                            && world.database.total_statements() == 0
                            && world.database.transactions().is_empty(),
                        "invalid request caused database activity",
                    )
                },
            ),
    ))
}

#[test]
fn forge_postgres_work_store_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_postgres_work_store.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 11);
}
