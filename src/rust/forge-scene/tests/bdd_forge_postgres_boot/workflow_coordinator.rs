//! Public workflow coordinator scenarios driven by the real PostgreSQL transaction factory.

use super::scripted_db::{
    jsonb_row, uuid_row, BoundParam, ExpectedStatement, ScriptedDatabase, TransactionOutcome,
    TransactionRecord,
};
use forge_postgres::io_client::TransactionMode;
use forge_postgres::workflow_adapter::PgWorkflowTxFactory;
use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::work_config::{native_policy_matches, parse_work_config};
use forge_work::workflow::{CoordinatorConfig, WorkflowStore};
use forge_work::workflow_tx::WorkflowTxFactory;
use forge_work::WorkError;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

#[path = "workflow_coordinator/continuation.rs"]
mod continuation;
#[path = "workflow_coordinator/owner.rs"]
mod owner;
#[path = "workflow_coordinator/retry_allowance.rs"]
mod retry_allowance;

const FEATURE: &str = include_str!("../../features/forge_postgres_workflow.feature");
const OWNER: &str = "fixture-owner";
const PROJECT: &str = "homelab";
const AUTHOR: &str = "codex-author";
const TASK: Uuid = Uuid::from_u128(0x7100);
const WORKFLOW: Uuid = Uuid::from_u128(0x7200);
const ROOT_TASK: Uuid = Uuid::from_u128(0x7300);
const RECEIPT: Uuid = Uuid::from_u128(0x7400);

#[derive(Default)]
struct World {
    database: ScriptedDatabase,
    results: Vec<Result<Value, WorkError>>,
}

impl World {
    fn expect_transaction(&self, statements: impl IntoIterator<Item = ExpectedStatement>) {
        let setup = [
            ExpectedStatement::execute("SET LOCAL lock_timeout='5s'", vec![], 0),
            ExpectedStatement::execute("SET LOCAL statement_timeout='10s'", vec![], 0),
        ];
        self.database.expect_tx(
            TransactionMode::Default,
            setup.into_iter().chain(statements),
        );
    }

    fn verify_transactions(
        &self,
        number: usize,
        statements: usize,
        outcome: TransactionOutcome,
    ) -> Result<(), String> {
        self.database.verify_consumed()?;
        ensure(
            self.database.acquisitions_ok() == number && self.database.acquisitions_err() == 0,
            "database acquired once per request",
        )?;
        let expected = vec![
            TransactionRecord {
                mode: TransactionMode::Default,
                outcome,
                statements,
            };
            number
        ];
        let actual = self.database.transactions();
        ensure(
            actual == expected && self.database.total_statements() == number * statements,
            format!("expected transaction trace {expected:?}, got {actual:?}"),
        )
    }

    fn tx_factory(&self) -> PgWorkflowTxFactory {
        PgWorkflowTxFactory::new(
            Arc::new(self.database.clone()),
            OWNER.into(),
            vec![PROJECT.into()],
        )
    }

    fn workflow_store(&self) -> Result<WorkflowStore, String> {
        let config = parse_work_config(&json!({
            "owner": OWNER,
            "allowed_projects": [PROJECT],
            "allowed_modes": ["plan", "implement", "review"],
            "profiles": {
                (AUTHOR): {
                    "backend": "codex",
                    "model": "gpt-5",
                    "resource_profile": "forge-coding-v10",
                    "branch": "feature/codex",
                },
                "codex-reviewer": {
                    "backend": "codex",
                    "model": "gpt-5",
                    "resource_profile": "forge-coding-v10",
                }
            },
            "project_workflows": {
                (PROJECT): {
                    "author_profile": AUTHOR,
                    "reviewer_profile": "codex-reviewer"
                }
            }
        }))?;
        Ok(WorkflowStore::new(
            CoordinatorConfig {
                owner: config.owner.clone(),
                allowed_projects: config.allowed_projects.clone(),
                allowed_modes: config.allowed_modes.clone(),
                max_pending: config.max_pending,
                profiles: vec![],
                project_workflows: config.project_workflows.clone(),
                repair_policy: config.repair_policy.clone(),
                workflow_policy_compatibility: config.workflow_policy_compatibility.clone(),
            },
            Box::new(config),
            Box::new(self.tx_factory()),
            Box::new(native_policy_matches),
            true,
        ))
    }
}

fn project_lock() -> ExpectedStatement {
    ExpectedStatement::execute(
        "SELECT pg_advisory_xact_lock(hashtextextended($1::text,$2::bigint))",
        vec![
            BoundParam::text("fixture-owner\nhomelab"),
            BoundParam::Int8(2026111901),
        ],
        1,
    )
}

fn json_row(
    sql: &'static str,
    params: Vec<BoundParam>,
    outcome: Option<&Value>,
) -> ExpectedStatement {
    ExpectedStatement::optional_row(
        sql,
        params,
        outcome.map(|value| jsonb_row("to_jsonb", value)),
    )
}

fn action_by_source(key: &str, action: Option<&Value>) -> ExpectedStatement {
    json_row(
        "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND kind=$2 AND source_key=$3) t",
        vec![
            BoundParam::Uuid(WORKFLOW),
            BoundParam::text("decide"),
            BoundParam::text(key),
        ],
        action,
    )
}

#[test]
fn forge_postgres_workflow_coordinator_feature() {
    let steps = retry_allowance::bind(continuation::bind(owner::bind(Steps::new())))
        .given(
            "the workflow database can return a UUID for the matching owner and root task",
            |world, _| {
                world.expect_transaction([ExpectedStatement::rows(
                    "SELECT id FROM forge_agent.coding_tasks WHERE owner_id=$1 AND id=$2 FOR UPDATE",
                    vec![BoundParam::text(OWNER), BoundParam::Uuid(ROOT_TASK)],
                    vec![uuid_row("id", ROOT_TASK)],
                )]);
                Ok(())
            },
        )
        .when("the coordinator requests the root task lock", |world, _| {
            let result = world.tx_factory().run(false, &mut |transaction| {
                transaction.lock_task(ROOT_TASK)?;
                Ok(Value::Null)
            });
            world.results.push(result);
            Ok(())
        })
        .then(
            "the owner-scoped lookup completes and the database commits without writing",
            |world, _| {
                ensure(
                    world.results == [Ok(Value::Null)],
                    format!("expected a successful lock, got {:?}", world.results),
                )?;
                world.verify_transactions(1, 3, TransactionOutcome::Committed)
            },
        )
        .then("the request is rejected with {}", |world, args| {
            ensure(
                world.results == [Err(WorkError::rejected(409, &args[0]))],
                format!("expected 409 {}, got {:?}", args[0], world.results),
            )
        });
    let report = verify(FEATURE, &steps)
        .unwrap_or_else(|errors| panic!("forge_postgres_workflow.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 10);
}
