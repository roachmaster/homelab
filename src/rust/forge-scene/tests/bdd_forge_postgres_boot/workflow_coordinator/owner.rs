//! Owner continuation scenarios bind saved history and receipt reads to one transaction.

use super::{
    action_by_source, json_row, project_lock, BoundParam, ExpectedStatement, TransactionOutcome,
    World, AUTHOR, OWNER, PROJECT, RECEIPT, TASK, WORKFLOW,
};
use crate::scripted_db::{bool_row, jsonb_row};
use forge_scene::bdd::{ensure, Steps};
use forge_work::owner_control::OwnerControlProvider;
use forge_work::reviewer_correction::ReviewerCorrectionResume;
use serde_json::{json, Value};
use std::rc::Rc;

const SOURCE_KEY: &str = "owner-code-resume:00000000-0000-0000-0000-000000007200";
const FOLLOWUP_PATTERN: &str = "owner-code-resume-v2:00000000-0000-0000-0000-000000007200:%";
const FOLLOWUP_POLICY: &str = "forge-owner-code-resume-v2";
const RECIPE_DIGEST: &str = "6d09ab97a69c1239df711e2021009a7f0796b3ea59bae53b44563623619e5106";
const NOTE: &str = "Continue the reviewed source";

fn command(key: &str) -> ReviewerCorrectionResume {
    ReviewerCorrectionResume {
        project_alias: PROJECT.into(),
        task_id: TASK,
        expected_revision: 7,
        agent_profile: AUTHOR.into(),
        reconciliation_receipt_id: RECEIPT,
        idempotency_key: key.into(),
        note: NOTE.into(),
    }
}

fn queued_receipt(revision: i64) -> Value {
    json!({
        "project_alias": PROJECT,
        "task_id": TASK.to_string(),
        "base_revision": 7,
        "revision": revision,
        "status": "queued",
        "recipe_digest": RECIPE_DIGEST,
    })
}

fn saved_action(key: &str, finish_receipt: Value) -> Value {
    json!({
        "action_id": "00000000-0000-0000-0000-000000007500",
        "owner_id": OWNER,
        "project_alias": PROJECT,
        "status": "completed",
        "intent": {
            "policy": "forge-owner-code-resume-v1",
            "workflow_id": WORKFLOW.to_string(),
            "recipe_digest": RECIPE_DIGEST,
            "request": {
                "project_alias": PROJECT,
                "task_id": TASK.to_string(),
                "expected_revision": 7,
                "agent_profile": AUTHOR,
                "reconciliation_receipt_id": RECEIPT.to_string(),
                "note": NOTE,
                "idempotency_key": key,
            },
        },
        "finish_receipt": finish_receipt,
    })
}

fn owner_scope(action: Option<&Value>) -> [ExpectedStatement; 3] {
    let task = json!({
        "id": TASK.to_string(),
        "workflow_id": WORKFLOW.to_string(),
        "workflow_required": true,
        "revision": 8,
        "status": "queued",
    });
    [
        project_lock(),
        json_row(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3 FOR UPDATE) t",
            vec![
                BoundParam::text(OWNER),
                BoundParam::text(PROJECT),
                BoundParam::Uuid(TASK),
            ],
            Some(&task),
        ),
        action_by_source(SOURCE_KEY, action),
    ]
}

fn no_followup_for_key(key: &str) -> ExpectedStatement {
    ExpectedStatement::rows(
        "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE owner_id=$1 AND project_alias=$2 AND workflow_id=$3 AND kind='decide' AND (source_key LIKE $4 OR intent->>'policy'=$5) AND intent->'request'->>'task_id'=$6 AND intent->'request'->>'idempotency_key'=$7 LIMIT 2) t",
        vec![
            BoundParam::text(OWNER),
            BoundParam::text(PROJECT),
            BoundParam::Uuid(WORKFLOW),
            BoundParam::text(FOLLOWUP_PATTERN),
            BoundParam::text(FOLLOWUP_POLICY),
            BoundParam::text(TASK.to_string()),
            BoundParam::text(key),
        ],
        vec![],
    )
}

fn orphan_check(orphaned: bool) -> ExpectedStatement {
    ExpectedStatement::optional_row(
        "SELECT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND owner_id=$2 AND kind='decide' AND (source_key LIKE $3 OR intent->>'policy'=$4)) AS x",
        vec![
            BoundParam::Uuid(WORKFLOW),
            BoundParam::text(OWNER),
            BoundParam::text(FOLLOWUP_PATTERN),
            BoundParam::text(FOLLOWUP_POLICY),
        ],
        Some(bool_row("x", orphaned)),
    )
}

fn mismatched_history() -> ExpectedStatement {
    ExpectedStatement::rows(
        "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND owner_id=$2 AND kind='decide' AND (source_key=$3 OR source_key LIKE $4 OR intent->>'policy' = ANY($5)) ORDER BY created_at, action_id LIMIT $6) t",
        vec![
            BoundParam::Uuid(WORKFLOW),
            BoundParam::text(OWNER),
            BoundParam::text(SOURCE_KEY),
            BoundParam::text(FOLLOWUP_PATTERN),
            BoundParam::TextArray(vec![
                "forge-owner-code-resume-v1".into(),
                FOLLOWUP_POLICY.into(),
            ]),
            BoundParam::Int8(33),
        ],
        vec![jsonb_row(
            "to_jsonb",
            &json!({"action_id": "00000000-0000-0000-0000-000000007501"}),
        )],
    )
}

fn existing_control_receipt(key: &str) -> ExpectedStatement {
    json_row(
        "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_control_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND idempotency_key=$4) t",
        vec![
            BoundParam::text(OWNER),
            BoundParam::text(PROJECT),
            BoundParam::Uuid(TASK),
            BoundParam::text(key),
        ],
        Some(
            &json!({"idempotency_key": key, "action": "cancel", "base_revision": 7, "result_revision": 8}),
        ),
    )
}

fn resume_owner(world: &mut World, key: &str, requests: usize) -> Result<(), String> {
    let flow = Rc::new(world.workflow_store()?);
    let provider = OwnerControlProvider::new(flow, None);
    let command = command(key);
    for _ in 0..requests {
        world.results.push(
            provider
                .resume(&command)
                .map(|value| value.unwrap_or(Value::Null)),
        );
    }
    Ok(())
}

pub(super) fn bind(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the workflow database can find the locked task and its completed owner continuation for key {}",
            |world, args| {
                let action = saved_action(
                    &args[0],
                    json!({"status": "owner_continued", "receipt": queued_receipt(8)}),
                );
                for _ in 0..2 {
                    world.expect_transaction(owner_scope(Some(&action)));
                }
                Ok(())
            },
        )
        .given(
            "the workflow database can find the locked task and its incomplete owner continuation for key {}",
            |world, args| {
                let action = saved_action(&args[0], Value::Null);
                world.expect_transaction(owner_scope(Some(&action)));
                Ok(())
            },
        )
        .given(
            "the workflow database can find a follow-up without an original continuation for key {}",
            |world, args| {
                world.expect_transaction(
                    owner_scope(None).into_iter().chain([
                        no_followup_for_key(&args[0]),
                        orphan_check(true),
                    ]),
                );
                Ok(())
            },
        )
        .given(
            "the workflow database can find an owner continuation outside its saved source history for key {}",
            |world, args| {
                let action = saved_action(
                    "prior-owner-resume",
                    json!({"status": "owner_continued", "receipt": queued_receipt(8)}),
                );
                world.expect_transaction(
                    owner_scope(Some(&action)).into_iter().chain([
                        no_followup_for_key(&args[0]),
                        mismatched_history(),
                    ]),
                );
                Ok(())
            },
        )
        .given(
            "the workflow database can find the key {} on an existing control receipt",
            |world, args| {
                world.expect_transaction(
                    owner_scope(None).into_iter().chain([
                        no_followup_for_key(&args[0]),
                        orphan_check(false),
                        existing_control_receipt(&args[0]),
                    ]),
                );
                Ok(())
            },
        )
        .when("the owner repeats continuation with key {} twice", |world, args| {
            resume_owner(world, &args[0], 2)
        })
        .when("the owner requests continuation with key {}", |world, args| {
            resume_owner(world, &args[0], 1)
        })
        .then("both responses retain revision {} and a queued receipt", |world, args| {
            let revision = args[0].parse::<i64>().map_err(|error| error.to_string())?;
            let expected = queued_receipt(revision);
            ensure(
                world.results == [Ok(expected.clone()), Ok(expected.clone())],
                format!("expected both responses to equal {expected}, got {:?}", world.results),
            )
        })
        .then(
            "only the project lock, task lookup, and owner action lookup commit twice",
            |world, _| world.verify_transactions(2, 5, TransactionOutcome::Committed),
        )
        .then(
            "only the project lock, task lookup, and owner action lookup roll back",
            |world, _| world.verify_transactions(1, 5, TransactionOutcome::RolledBack),
        )
        .then(
            "the action replay lookup and orphan check finish without queueing work",
            |world, _| world.verify_transactions(1, 7, TransactionOutcome::RolledBack),
        )
        .then(
            "the bounded owner history lookup rolls back before the control receipt lookup",
            |world, _| world.verify_transactions(1, 7, TransactionOutcome::RolledBack),
        )
        .then(
            "the owner scoped control receipt lookup rolls back without writing a replacement",
            |world, _| world.verify_transactions(1, 8, TransactionOutcome::RolledBack),
        )
}
