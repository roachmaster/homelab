//! Plan recovery scenarios keep the original task, attempt, and receipt scoped.

use super::{
    action_by_source, json_row, project_lock, BoundParam, ExpectedStatement, TransactionOutcome,
    World, OWNER, PROJECT, RECEIPT, ROOT_TASK, TASK, WORKFLOW,
};
use crate::scripted_db::{jsonb_row, uuid_row};
use forge_scene::bdd::Steps;
use forge_work::workflow_continuation::{
    RetryEvidencePort, UnstartedPlanResume, WorkflowContinuation,
};
use forge_work::WorkError;
use serde_json::{json, Value};
use uuid::Uuid;

const ATTEMPT: Uuid = Uuid::from_u128(0x7600);
const SOURCE_ACTION: Uuid = Uuid::from_u128(0x7700);
const IDEMPOTENCY_KEY: Uuid = Uuid::from_u128(0x7800);
const REVISION: i64 = 7;
const UNIT: &str = "forge-coding-plan-fixture.scope";

struct NoRetryEvidence;

impl RetryEvidencePort for NoRetryEvidence {
    fn read(
        &self,
        _owner: &str,
        _project: &str,
        _workflow_id: Uuid,
    ) -> Result<Vec<Value>, WorkError> {
        panic!("plan recovery must not inspect a retry budget before validating evidence")
    }
}

fn locked_task(task_id: Uuid, row: &Value) -> ExpectedStatement {
    json_row(
        "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_tasks WHERE owner_id=$1 AND id=$2 FOR UPDATE) t",
        vec![BoundParam::text(OWNER), BoundParam::Uuid(task_id)],
        Some(row),
    )
}

fn lineage_lookup(action: Option<Uuid>) -> [ExpectedStatement; 10] {
    [
        project_lock(),
        ExpectedStatement::rows(
            "SELECT workflow_id FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND id=$3",
            vec![
                BoundParam::text(OWNER),
                BoundParam::text(PROJECT),
                BoundParam::Uuid(TASK),
            ],
            vec![uuid_row("workflow_id", WORKFLOW)],
        ),
        project_lock(),
        ExpectedStatement::rows(
            "SELECT root_task_id FROM forge_agent.coding_workflows WHERE workflow_id=$1 AND owner_id=$2 AND project_alias=$3",
            vec![
                BoundParam::Uuid(WORKFLOW),
                BoundParam::text(OWNER),
                BoundParam::text(PROJECT),
            ],
            vec![uuid_row("root_task_id", ROOT_TASK)],
        ),
        locked_task(ROOT_TASK, &json!({"id": ROOT_TASK.to_string()})),
        ExpectedStatement::rows(
            "SELECT id FROM forge_agent.coding_tasks WHERE workflow_id=$1 ORDER BY id FOR UPDATE",
            vec![BoundParam::Uuid(WORKFLOW)],
            vec![uuid_row("id", TASK), uuid_row("id", ROOT_TASK)],
        ),
        json_row(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_workflows WHERE workflow_id=$1 FOR UPDATE) t",
            vec![BoundParam::Uuid(WORKFLOW)],
            Some(&json!({
                "workflow_id": WORKFLOW.to_string(),
                "root_task_id": ROOT_TASK.to_string(),
                "owner_id": OWNER,
                "project_alias": PROJECT,
                "enabled": false,
                "phase": "escalated",
                "escalation_reason": "Agent stopped: needs_reconcile",
            })),
        ),
        action_by_source(
            "unstarted-plan-resume:00000000-0000-0000-0000-000000007600",
            None,
        ),
        locked_task(
            TASK,
            &json!({
                "id": TASK.to_string(),
                "mode": "plan",
                "status": "needs_reconcile",
                "revision": REVISION,
                "latest_attempt_id": ATTEMPT.to_string(),
                "parent_task_id": ROOT_TASK.to_string(),
                "repair_root_task_id": ROOT_TASK.to_string(),
            }),
        ),
        ExpectedStatement::rows(
            "SELECT action_id FROM forge_agent.coding_workflow_actions WHERE workflow_id=$1 AND status='completed' AND source_key LIKE 'policy-continuation:%' AND finish_receipt->'receipt'->>'task_id'=$2",
            vec![
                BoundParam::Uuid(WORKFLOW),
                BoundParam::text(TASK.to_string()),
            ],
            action
                .into_iter()
                .map(|id| uuid_row("action_id", id))
                .collect(),
        ),
    ]
}

fn materialization_lookup() -> [ExpectedStatement; 3] {
    [
        ExpectedStatement::rows(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_attempts WHERE task_id=$1 ORDER BY attempt_no) t",
            vec![BoundParam::Uuid(TASK)],
            vec![jsonb_row(
                "to_jsonb",
                &json!({
                    "attempt_id": ATTEMPT.to_string(),
                    "phase": "stopped",
                    "reservation_active": false,
                    "unit_name": UNIT,
                }),
            )],
        ),
        json_row(
            "SELECT to_jsonb(t) FROM (SELECT * FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND task_id=$2 AND receipt_id=$3) t",
            vec![
                BoundParam::text(OWNER),
                BoundParam::Uuid(TASK),
                BoundParam::Uuid(RECEIPT),
            ],
            Some(&json!({
                "receipt_id": RECEIPT.to_string(),
                "attempt_id": ATTEMPT.to_string(),
                "task_revision": REVISION,
                "stop_proof": {"scope_stopped": true, "unit_name": UNIT, "source": "systemd"},
            })),
        ),
        ExpectedStatement::rows(
            "SELECT to_jsonb(t) FROM (SELECT payload FROM forge_agent.coding_events WHERE task_id=$1 AND event_kind='checkpoint' AND payload->>'stage'='unstarted_plan_workspace_materialized' AND payload->>'attempt_id'=$2) t",
            vec![
                BoundParam::Uuid(TASK),
                BoundParam::text(ATTEMPT.to_string()),
            ],
            vec![],
        ),
    ]
}

pub(super) fn bind(steps: Steps<World>) -> Steps<World> {
    steps
        .given(
            "the workflow database can find the stopped plan but no completed continuation action",
            |world, _| {
                world.expect_transaction(lineage_lookup(None));
                Ok(())
            },
        )
        .given(
            "the workflow database can find the stopped plan and stop receipt without a materialization attestation",
            |world, _| {
                world.expect_transaction(
                    lineage_lookup(Some(SOURCE_ACTION))
                        .into_iter()
                        .chain(materialization_lookup()),
                );
                Ok(())
            },
        )
        .when("the operator tries to resume the stopped plan", |world, _| {
            let flow = world.workflow_store()?;
            let provider = WorkflowContinuation::new(Box::new(NoRetryEvidence), vec![]);
            let command = UnstartedPlanResume::new(
                PROJECT,
                TASK,
                ATTEMPT,
                REVISION,
                RECEIPT,
                IDEMPOTENCY_KEY,
                "1234567890abcdef1234567890abcdef12345678",
            )?;
            world.results.push(provider.resume_unstarted_plan(&flow, &command));
            Ok(())
        })
        .then(
            "the locked workflow and continuation action lookups roll back before reading attempts",
            |world, _| world.verify_transactions(1, 12, TransactionOutcome::RolledBack),
        )
        .then(
            "the attempt, stop receipt, and materialization lookups roll back before retry admission",
            |world, _| world.verify_transactions(1, 15, TransactionOutcome::RolledBack),
        )
}
