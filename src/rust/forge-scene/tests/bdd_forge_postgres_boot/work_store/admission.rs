//! Submission, queue capacity, base fencing, and submission replay expectations.

use super::super::scripted_db::{BoundParam, ExpectedStatement};
use super::{
    actor, receipt_reads, scope, World, BASE, OWNER, PROJECT, RECEIPT_EVENT, RECIPE, TASK,
};
use forge_postgres::io_client::{DatabaseRow, FixtureColumn};
use forge_scene::bdd::{ensure, Steps};
use forge_work::work_requests::SubmitRequest;
use forge_work::WorkAdmissionPort;
use serde_json::{json, Value};
use tokio_postgres::types::Type;
use uuid::Uuid;

const KEY: &str = "build-worker";
const SUBMISSION_DIGEST: &str = "a373db2678a3e93f0a2b7b57b0b74473a9092cb64163a2d23057e48a92e90d14";
const FROZEN_POLICY_DIGEST: &str =
    "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
// Canonical submission intent with the frozen policy digest and no policy ID.
const FROZEN_SUBMISSION_DIGEST: &str =
    "34d324b7ec8fac3ed66366ea3da61fe2c00e51c45aa3b59473c4a92aa36f3da5";

fn request() -> SubmitRequest {
    SubmitRequest {
        workflow_policy_id: None,
        delivery_admission: None,
        project_alias: PROJECT.into(),
        base_revision: BASE.into(),
        mode: "implement".into(),
        agent_profile: "codex".into(),
        recipe_digest: RECIPE.into(),
        prompt: "Build the worker".into(),
        acceptance_criteria: "The check passes".into(),
        idempotency_key: KEY.into(),
        auto_repair: false,
        workflow_policy_digest: None,
        workflow_snapshot: None,
        actor: actor(),
        task_kind: "feature".into(),
        defect: None,
    }
}

fn stored_receipt() -> Value {
    json!({
        "task_id": TASK.to_string(),
        "project_alias": PROJECT,
        "revision": 1,
        "status": "queued",
        "recipe_digest": RECIPE,
        "actor": { "kind": "operator", "id": OWNER },
    })
}

fn receipt_scope() -> Vec<BoundParam> {
    [scope(), vec![BoundParam::text(KEY)]].concat()
}

fn read_submission_receipt(digest: Option<&str>) -> [ExpectedStatement; 2] {
    let rows = digest
        .map(|digest| {
            DatabaseRow::fixture(vec![
                FixtureColumn::new("intent_digest", Type::TEXT, &digest),
                FixtureColumn::new("receipt_json", Type::JSONB, &stored_receipt()),
            ])
        })
        .into_iter()
        .collect();
    [
        ExpectedStatement::execute(
            "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1::text, $2::bigint))",
            vec![
                BoundParam::text(format!("{OWNER}\n{PROJECT}")),
                BoundParam::Int8(2026111901),
            ],
            0,
        ),
        ExpectedStatement::rows(
            "SELECT t.intent_digest, e.payload AS receipt_json FROM forge_agent.coding_tasks t JOIN forge_agent.coding_events e ON (e.owner_id, e.project_alias, e.task_id) = (t.owner_id, t.project_alias, t.id) AND e.sequence = 1 WHERE t.owner_id = $1 AND t.project_alias = $2 AND t.idempotency_key = $3",
            receipt_scope(),
            rows,
        ),
    ]
}

fn read_frozen_policy(rows: Vec<DatabaseRow>) -> ExpectedStatement {
    ExpectedStatement::rows(
        "SELECT w.policy_digest,i.workflow_policy_id FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w ON w.workflow_id=t.workflow_id LEFT JOIN forge_agent.coding_task_identities i ON (i.owner_id,i.project_alias,i.task_id)=(t.owner_id,t.project_alias,t.id) WHERE t.owner_id=$1 AND t.project_alias=$2 AND t.idempotency_key=$3",
        receipt_scope(),
        rows,
    )
}

fn pending_count(count: i64) -> ExpectedStatement {
    ExpectedStatement::rows(
        "SELECT count(*) AS pending FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND status IN ('queued','running','cancel_requested')",
        scope(),
        vec![DatabaseRow::fixture(vec![FixtureColumn::new("pending", Type::INT8, &count)])],
    )
}

pub(super) fn bind(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the work database can find a matching first-event submission receipt and a running task at revision {}",
            |world, args| {
                let revision = args[0].parse::<i64>().map_err(|e| e.to_string())?;
                world.expect(
                    read_submission_receipt(Some(SUBMISSION_DIGEST))
                        .into_iter()
                        .chain(receipt_reads("running", revision, 1)),
                );
                Ok(())
            },
        )
        .given(
            "the work database can find the submission receipt under its frozen policy and a running task at revision {}",
            |world, args| {
                let revision = args[0].parse::<i64>().map_err(|error| error.to_string())?;
                let policy = DatabaseRow::fixture(vec![
                    FixtureColumn::new("policy_digest", Type::TEXT, &FROZEN_POLICY_DIGEST),
                    FixtureColumn::new("workflow_policy_id", Type::UUID, &Uuid::from_u128(97)),
                ]);
                world.expect(
                    read_submission_receipt(Some(FROZEN_SUBMISSION_DIGEST))
                        .into_iter()
                        .chain([read_frozen_policy(vec![policy])])
                        .chain(receipt_reads("running", revision, 1)),
                );
                Ok(())
            },
        )
        .given(
            "the work database can find a conflicting submission receipt with no matching policy evidence",
            |world, _| {
                world.expect(
                    read_submission_receipt(Some(SUBMISSION_DIGEST))
                        .into_iter()
                        .chain([read_frozen_policy(vec![])]),
                );
                Ok(())
            },
        )
        .given(
            "the work database can find no submission receipt and {} pending tasks",
            |world, args| {
                let pending = args[0].parse::<i64>().map_err(|e| e.to_string())?;
                world.expect(
                    read_submission_receipt(None)
                        .into_iter()
                        .chain([pending_count(pending)]),
                );
                Ok(())
            },
        )
        .given(
            "the work database can report one pending task and a newer completed merge",
            |world, _| {
                world.expect(read_submission_receipt(None).into_iter().chain([
                    pending_count(1),
                    ExpectedStatement::rows(
                        "SELECT a.finish_receipt->'receipt'->>'merge_commit' AS head FROM forge_agent.coding_workflow_actions a JOIN forge_agent.coding_workflows w USING (workflow_id) WHERE a.owner_id = $1 AND a.project_alias = $2 AND a.kind = 'merge' AND a.status = 'completed' AND a.finish_receipt->>'status' = 'merged' AND a.finish_receipt->'receipt'->>'merge_commit' = a.intent->>'merge_commit' AND w.phase = 'completed' ORDER BY a.updated_at DESC, a.action_id DESC LIMIT 1",
                        scope(),
                        vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                            "head",
                            Type::TEXT,
                            &"eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                        )])],
                    ),
                ]));
                Ok(())
            },
        )
        .when("the operator submits the same work again", |world, _| {
            world.result = Some(world.store()?.submit(&request()));
            Ok(())
        })
        .when("the operator submits changed work with the same key", |world, _| {
            let request = SubmitRequest {
                prompt: "Build a different worker".into(),
                ..request()
            };
            world.result = Some(world.store()?.submit(&request));
            Ok(())
        })
        .when("the operator submits new work", |world, _| {
            world.result = Some(world.store()?.submit(&request()));
            Ok(())
        })
        .when(
            "the operator submits workflow work against the old base",
            |world, _| {
                let request = SubmitRequest {
                    workflow_snapshot: Some(json!({"policy_digest": "managed-policy"})),
                    ..request()
                };
                world.result = Some(world.store()?.submit(&request));
                Ok(())
            },
        )
        .when("the operator submits an empty prompt", |world, _| {
            let request = SubmitRequest {
                prompt: " ".into(),
                ..request()
            };
            world.result = Some(world.store()?.submit(&request));
            Ok(())
        })
        .then(
            "the original queued receipt is returned with the current running task",
            |world, _| {
                let outcome = world.result()?.as_ref().map_err(|e| e.to_string())?;
                ensure(
                    outcome.replayed
                        && outcome.receipt_id == RECEIPT_EVENT
                        && outcome.task.task_id == TASK
                        && outcome.task.status == "running"
                        && outcome.task.revision == 3
                        && outcome.recorded_receipt == Some(stored_receipt()),
                    format!("wrong submit replay outcome: {outcome:?}"),
                )
            },
        )
}
