//! Expectations for reviewed repairs, durable receipt replay, and transaction rollback.

use super::super::scripted_db::{jsonb_row, BoundParam, ExpectedStatement};
use super::{
    actor, receipt_reads, recipe_read, task_scope, World, BASE, CORRELATION, OWNER, PROJECT,
    RECEIPT_EVENT, RECIPE, TASK,
};
use forge_postgres::io_client::{DatabaseRow, FixtureColumn, StatementKind};
use forge_postgres::AdapterError;
use forge_scene::bdd::{ensure, Steps};
use forge_work::decision_requests::RepairRequest;
use forge_work::{WorkDecisionPort, WorkError};
use serde_json::{json, Value};
use tokio_postgres::types::Type;
use uuid::Uuid;

const KEY: &str = "repair-worker";
const CANDIDATE: &str = "cccccccccccccccccccccccccccccccccccccccc";
const ORIGINAL_PIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NOTE: &str = "Fix the failed check";
const INTENT: &str = "11b8b058128ab5cf7905296c6cbf2a886e1e1bffc1622157423afc143574ba0d";
const REVIEW: Uuid = Uuid::from_u128(0x00000000_0000_4000_8000_000000000504);
const FEEDBACK: Uuid = Uuid::from_u128(0x00000000_0000_4000_8000_000000000505);
const CHILD: Uuid = Uuid::from_u128(0x00000000_0000_4000_8000_000000000506);
const SCHEDULE: &str = "SELECT forge_agent.coding_schedule_repair($1,$2)::text AS repair_task_id";

fn request(revision: i64) -> RepairRequest {
    RepairRequest {
        project_alias: PROJECT.into(),
        task_id: TASK,
        expected_revision: revision,
        candidate_commit: CANDIDATE.into(),
        agent_profile: "codex".into(),
        note: NOTE.into(),
        findings: json!([]),
        idempotency_key: KEY.into(),
        recipe_digest: Some(RECIPE.into()),
        actor: actor(),
    }
}

fn repair_receipt() -> Value {
    json!({
        "project_alias": PROJECT,
        "task_id": TASK.to_string(),
        "base_revision": 7,
        "revision": 8,
        "status": "completed",
        "repair_task_id": CHILD.to_string(),
    })
}

fn locked_task(revision: i64) -> DatabaseRow {
    DatabaseRow::fixture(vec![
        FixtureColumn::new("status", Type::TEXT, &"completed"),
        FixtureColumn::new("mode", Type::TEXT, &"implement"),
        FixtureColumn::new("plan_decision_id", Type::UUID, &None::<Uuid>),
        FixtureColumn::new("revision", Type::INT8, &revision),
        FixtureColumn::new("latest_attempt_id", Type::UUID, &None::<Uuid>),
        FixtureColumn::new("review_required", Type::BOOL, &true),
        FixtureColumn::new("workflow_required", Type::BOOL, &false),
        FixtureColumn::new("base_revision", Type::TEXT, &BASE),
        FixtureColumn::new("workflow_id", Type::UUID, &None::<Uuid>),
        FixtureColumn::new("repair_root_task_id", Type::UUID, &None::<Uuid>),
        FixtureColumn::new("title", Type::TEXT, &"Build the worker"),
        FixtureColumn::new("correlation_id", Type::UUID, &CORRELATION),
    ])
}

fn read_control_record(task_rev: i64, found: bool) -> [ExpectedStatement; 2] {
    let rows = if found {
        vec![DatabaseRow::fixture(vec![
            FixtureColumn::new("action", Type::TEXT, &"repair"),
            FixtureColumn::new("intent_digest", Type::TEXT, &INTENT),
            FixtureColumn::new("receipt_json", Type::JSONB, &repair_receipt()),
        ])]
    } else {
        vec![]
    };
    [
        ExpectedStatement::rows(
            "SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE",
            task_scope(),
            vec![locked_task(task_rev)],
        ),
        ExpectedStatement::rows(
            "SELECT action, intent_digest, receipt_json FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4",
            [task_scope(), vec![BoundParam::text(KEY)]].concat(),
            rows,
        ),
    ]
}

fn repair_pin() -> Value {
    json!({"mode": "implement", "profile": "codex"})
}

fn original_pin() -> Value {
    json!({"mode": "implement", "profile": "grok"})
}

fn open_finding() -> Value {
    json!({"finding_id": "check-result", "status": "open", "summary": "A worker check fails"})
}

fn candidate_review() -> DatabaseRow {
    let verification = json!({"candidate_workspace_digest": "reviewed-workspace"});
    let findings = json!([
        open_finding(),
        {"finding_id": "previous-issue", "status": "verified", "summary": "Already fixed"},
    ]);
    DatabaseRow::fixture(vec![
        FixtureColumn::new("verification", Type::JSONB, &verification),
        FixtureColumn::new("findings", Type::JSONB, &findings),
        FixtureColumn::new("review_id", Type::UUID, &REVIEW),
    ])
}

fn read_recipe_and_review(review: Option<DatabaseRow>) -> [ExpectedStatement; 2] {
    [
        recipe_read(vec![jsonb_row("pinned_recipe", &repair_pin())]),
        ExpectedStatement::rows(
            "SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND candidate_commit=$4 ORDER BY review_no DESC LIMIT 1 FOR UPDATE",
            [task_scope(), vec![BoundParam::text(CANDIDATE)]].concat(),
            review.into_iter().collect(),
        ),
    ]
}

fn set_recipe_pin(profile: &str, recipe: Value, digest: &str) -> ExpectedStatement {
    ExpectedStatement::execute(
        "UPDATE forge_agent.coding_tasks SET agent_profile=$1, pinned_recipe=$2, recipe_digest=$3 WHERE owner_id=$4 AND project_alias=$5 AND id=$6",
        [
            vec![
                BoundParam::text(profile),
                BoundParam::Jsonb(recipe),
                BoundParam::text(digest),
            ],
            task_scope(),
        ]
        .concat(),
        1,
    )
}

fn read_parent_pin() -> ExpectedStatement {
    ExpectedStatement::rows(
        "SELECT agent_profile, pinned_recipe, recipe_digest FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3",
        task_scope(),
        vec![DatabaseRow::fixture(vec![
            FixtureColumn::new("agent_profile", Type::TEXT, &"grok"),
            FixtureColumn::new("pinned_recipe", Type::JSONB, &original_pin()),
            FixtureColumn::new("recipe_digest", Type::TEXT, &ORIGINAL_PIN),
        ])],
    )
}

fn record_feedback() -> ExpectedStatement {
    ExpectedStatement::rows(
        "SELECT forge_agent.coding_make_feedback($1,$2,'repair',$3,$4)::text AS feedback_id",
        vec![
            BoundParam::Uuid(REVIEW),
            BoundParam::Uuid(TASK),
            BoundParam::text(NOTE),
            BoundParam::Jsonb(json!([open_finding()])),
        ],
        vec![DatabaseRow::fixture(vec![FixtureColumn::new(
            "feedback_id",
            Type::TEXT,
            &FEEDBACK.to_string(),
        )])],
    )
}

fn schedule_params() -> Vec<BoundParam> {
    vec![BoundParam::Uuid(REVIEW), BoundParam::Uuid(FEEDBACK)]
}

fn repair_writes() -> impl Iterator<Item = ExpectedStatement> {
    read_control_record(7, false)
        .into_iter()
        .chain(read_recipe_and_review(Some(candidate_review())))
        .chain([
            read_parent_pin(),
            set_recipe_pin("codex", repair_pin(), RECIPE),
            record_feedback(),
        ])
}

fn record_control() -> [ExpectedStatement; 4] {
    let receipt = repair_receipt();
    let mut event = receipt.clone();
    event["actor"] = json!({ "kind": "operator", "id": OWNER });
    [
        ExpectedStatement::execute(
            "UPDATE forge_agent.coding_tasks SET revision=$1, updated_at=clock_timestamp() WHERE owner_id=$2 AND project_alias=$3 AND id=$4 AND revision=$5",
            [vec![BoundParam::Int8(8)], task_scope(), vec![BoundParam::Int8(7)]].concat(),
            1,
        ),
        ExpectedStatement::execute(
            "INSERT INTO forge_agent.coding_control_receipts(owner_id,project_alias,task_id,action,idempotency_key,intent_digest,base_revision,result_revision,receipt_json) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)",
            [
                task_scope(),
                vec![
                    BoundParam::text("repair"),
                    BoundParam::text(KEY),
                    BoundParam::text(INTENT),
                    BoundParam::Int8(7),
                    BoundParam::Int8(8),
                    BoundParam::Jsonb(receipt),
                ],
            ]
            .concat(),
            1,
        ),
        ExpectedStatement::execute(
            "INSERT INTO forge_agent.coding_events(owner_id,project_alias,task_id,sequence,event_kind,payload) SELECT $1,$2,$3,coalesce(max(sequence),0)+1,$4,$5 FROM forge_agent.coding_events WHERE owner_id=$6 AND project_alias=$7 AND task_id=$8",
            [
                task_scope(),
                vec![BoundParam::text("checkpoint"), BoundParam::Jsonb(event)],
                task_scope(),
            ]
            .concat(),
            1,
        ),
        ExpectedStatement::execute(
            "SELECT pg_catalog.pg_notify($1, '')",
            vec![BoundParam::text("forge_coding_jobs")],
            0,
        ),
    ]
}

pub(super) fn bind(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the work database can schedule repair from an existing review with open and resolved findings",
            |world, _| {
                world.expect(
                    repair_writes()
                        .chain([
                            ExpectedStatement::rows(
                                SCHEDULE,
                                schedule_params(),
                                vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                                    "repair_task_id",
                                    Type::TEXT,
                                    &CHILD.to_string(),
                                )])],
                            ),
                            set_recipe_pin("grok", original_pin(), ORIGINAL_PIN),
                        ])
                        .chain(record_control())
                        .chain(receipt_reads("completed", 8, 8)),
                );
                Ok(())
            },
        )
        .given(
            "the work database can refuse a repair schedule after the recipe pin and feedback writes",
            |world, _| {
                world.expect(repair_writes().chain([ExpectedStatement::error(
                    SCHEDULE,
                    StatementKind::Rows,
                    schedule_params(),
                    AdapterError::OutcomeConflict("repair scheduling refused by fixture".into()),
                )]));
                Ok(())
            },
        )
        .given(
            "the work database can find the matching repair receipt at revision {}",
            |world, args| {
                let rev = args[0].parse::<i64>().map_err(|e| e.to_string())?;
                world.expect(
                    read_control_record(rev, true)
                        .into_iter()
                        .chain(receipt_reads("completed", rev, rev)),
                );
                Ok(())
            },
        )
        .given(
            "the work database can lock task revision {} and find no repair receipt",
            |world, args| {
                let revision = args[0].parse::<i64>().map_err(|e| e.to_string())?;
                world.expect(read_control_record(revision, false));
                Ok(())
            },
        )
        .given(
            "the work database can find a pending source review without a usable candidate review",
            |world, _| {
                world.expect(
                    read_control_record(7, false)
                        .into_iter()
                        .chain(read_recipe_and_review(None))
                        .chain([ExpectedStatement::rows(
                            "SELECT 1 FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND phase='source' AND status IN ('pending','checking')",
                            task_scope(),
                            vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                                "?column?",
                                Type::INT4,
                                &1_i32,
                            )])],
                        )]),
                );
                Ok(())
            },
        )
        .when(
            "the operator requests a repair for task revision {}",
            |world, args| {
                let revision = args[0].parse::<i64>().map_err(|e| e.to_string())?;
                world.result = Some(world.store()?.repair(&request(revision)));
                Ok(())
            },
        )
        .then(
            "the completed parent advances to revision {} with a recorded child task receipt",
            |world, args| {
                let revision = args[0].parse::<i64>().map_err(|e| e.to_string())?;
                let outcome = world.result()?.as_ref().map_err(|e| e.to_string())?;
                ensure(
                    !outcome.replayed
                        && outcome.receipt_id == RECEIPT_EVENT
                        && outcome.task.task_id == TASK
                        && outcome.task.status == "completed"
                        && outcome.task.revision == revision
                        && outcome.recorded_receipt == Some(repair_receipt()),
                    format!("wrong repair outcome: {outcome:?}"),
                )
            },
        )
        .then("the work store reports the database schedule error", |world, _| {
            let expected = WorkError::store("outcome conflict: repair scheduling refused by fixture");
            let result = world.result()?;
            ensure(
                result.as_ref().err() == Some(&expected),
                format!("expected {expected}, got {result:?}"),
            )
        })
        .then(
            "the saved repair receipt is returned with its original event identity",
            |world, _| {
                let outcome = world.result()?.as_ref().map_err(|e| e.to_string())?;
                ensure(
                    outcome.replayed
                        && outcome.receipt_id == RECEIPT_EVENT
                        && outcome.task.task_id == TASK
                        && outcome.task.status == "completed"
                        && outcome.task.revision == 8
                        && outcome.recorded_receipt == Some(repair_receipt()),
                    format!("wrong repair replay outcome: {outcome:?}"),
                )
            },
        )
}
