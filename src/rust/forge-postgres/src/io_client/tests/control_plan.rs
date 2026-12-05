//! Rows and writes for a standalone, previously published plan in the runner component fixture.
use super::*;

const ATTEMPT: &str = "SELECT * FROM forge_agent.coding_attempts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4";
const RECONCILED: &str = "SELECT workspace_digest FROM forge_agent.coding_reconciliation_receipts WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND attempt_id=$4 ORDER BY created_at DESC LIMIT 1";
const CAPACITY: &str = "SELECT count(*) AS pending FROM forge_agent.coding_tasks WHERE owner_id=$1 AND project_alias=$2 AND status IN ('queued','running','cancel_requested')";
const INSERT_DECISION: &str = "INSERT INTO forge_agent.coding_plan_decisions (decision_id, owner_id, project_alias, task_id, plan_attempt_id, plan_sha256, source_revision, base_revision, decision, agent_profile, note, idempotency_key, receipt_json) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)";
const UPDATE_TASK: &str = "UPDATE forge_agent.coding_tasks SET status=$1, mode=$2, revision=$3, agent_profile=$4, pinned_recipe=$5, recipe_digest=$6, plan_decision_id=$7, resume_workspace_digest=$8, accepted_at=NULL, cancelled_at=CASE WHEN $9='cancelled' THEN clock_timestamp() ELSE NULL END, review_note=$10, auto_repair=$11, review_required=$12, updated_at=clock_timestamp() WHERE owner_id=$13 AND project_alias=$14 AND id=$15 AND revision=$16";
const SAVE_RECEIPT: &str = "INSERT INTO forge_agent.coding_control_receipts (owner_id, project_alias, task_id, action, idempotency_key, intent_digest, base_revision, result_revision, receipt_json) VALUES ($1, $2, $3, 'plan_decide', $4, $5, $6, $7, $8)";
const APPEND_EVENT: &str = "INSERT INTO forge_agent.coding_events(owner_id,project_alias,task_id,sequence,event_kind,payload) SELECT $1,$2,$3,coalesce(max(sequence),0)+1,$4,$5 FROM forge_agent.coding_events WHERE owner_id=$6 AND project_alias=$7 AND task_id=$8";

impl Transaction<'_> {
    pub(super) fn locked_task(&self) -> StatementResult {
        row(vec![
            FixtureColumn::new("plan_decision_id", Type::UUID, &Option::<Uuid>::None),
            FixtureColumn::new("workflow_id", Type::UUID, &Option::<Uuid>::None),
            FixtureColumn::new("repair_root_task_id", Type::UUID, &Option::<Uuid>::None),
            FixtureColumn::new("title", Type::TEXT, &Option::<String>::None),
            FixtureColumn::new("correlation_id", Type::UUID, &EVENT),
            FixtureColumn::new("review_required", Type::BOOL, &true),
            FixtureColumn::new("status", Type::TEXT, &self.0.status),
            FixtureColumn::new("mode", Type::TEXT, &self.0.mode),
            FixtureColumn::new("revision", Type::INT8, &self.0.revision),
            FixtureColumn::new("workflow_required", Type::BOOL, &false),
            FixtureColumn::new("latest_attempt_id", Type::UUID, &PLAN_ATTEMPT),
            FixtureColumn::new("base_revision", Type::TEXT, &"a".repeat(40)),
            FixtureColumn::new("pinned_recipe", Type::JSONB, &json!({"mode":"plan"})),
            FixtureColumn::new("recipe_digest", Type::TEXT, &"b".repeat(64)),
            FixtureColumn::new("agent_profile", Type::TEXT, &"grok-primary"),
        ])
    }
    pub(super) fn plan_statement(&mut self, s: &Statement<'_>) -> StatementResult {
        match s.sql {
            ATTEMPT => {
                scoped(s);
                assert_eq!(value::<Uuid>(s, 3, Type::UUID), PLAN_ATTEMPT);
                let published = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
                row(vec![
                    FixtureColumn::new("pinned_recipe", Type::JSONB, &json!({"mode":"plan"})),
                    FixtureColumn::new("phase", Type::TEXT, &"stopped"),
                    FixtureColumn::new("reservation_active", Type::BOOL, &false),
                    FixtureColumn::new(
                        "lease_expires_at",
                        Type::TIMESTAMPTZ,
                        &None::<chrono::DateTime<chrono::Utc>>,
                    ),
                    FixtureColumn::new("published_at", Type::TIMESTAMPTZ, &published),
                    FixtureColumn::new("result_sha256", Type::TEXT, &"a".repeat(64)),
                ])
            }
            RECONCILED => {
                scoped(s);
                assert_eq!(value::<Uuid>(s, 3, Type::UUID), PLAN_ATTEMPT);
                row(vec![FixtureColumn::new(
                    "workspace_digest",
                    Type::TEXT,
                    &"d".repeat(64),
                )])
            }
            CAPACITY => {
                assert_eq!(value::<String>(s, 0, Type::TEXT), OWNER);
                assert_eq!(value::<String>(s, 1, Type::TEXT), PROJECT);
                row(vec![FixtureColumn::new("pending", Type::INT8, &0_i64)])
            }
            INSERT_DECISION => {
                assert_eq!(value::<String>(s, 1, Type::TEXT), OWNER);
                assert_eq!(value::<String>(s, 2, Type::TEXT), PROJECT);
                assert_eq!(value::<Uuid>(s, 3, Type::UUID), TASK);
                assert_eq!(value::<Uuid>(s, 4, Type::UUID), PLAN_ATTEMPT);
                assert_eq!(value::<String>(s, 5, Type::TEXT), "a".repeat(64));
                self.0.decisions.push(value(s, 0, Type::UUID));
                StatementResult::Affected(1)
            }
            UPDATE_TASK => {
                assert_eq!(value::<String>(s, 12, Type::TEXT), OWNER);
                assert_eq!(value::<String>(s, 13, Type::TEXT), PROJECT);
                assert_eq!(value::<Uuid>(s, 14, Type::UUID), TASK);
                if value::<i64>(s, 15, Type::INT8) != self.0.revision {
                    return StatementResult::Affected(0);
                }
                assert_eq!(
                    Some(&value::<Uuid>(s, 6, Type::UUID)),
                    self.0.decisions.last()
                );
                self.0.status = value(s, 0, Type::TEXT);
                self.0.mode = value(s, 1, Type::TEXT);
                self.0.revision = value(s, 2, Type::INT8);
                StatementResult::Affected(1)
            }
            SAVE_RECEIPT => {
                scoped(s);
                let stored = (
                    "plan_decide".into(),
                    value(s, 3, Type::TEXT),
                    value(s, 4, Type::TEXT),
                    value(s, 7, Type::JSONB),
                );
                assert!(self.0.receipt.replace(stored).is_none());
                StatementResult::Affected(1)
            }
            APPEND_EVENT => {
                scoped(s);
                assert_eq!(value::<String>(s, 3, Type::TEXT), "resumed");
                self.0.decision_event = Some(value(s, 4, Type::JSONB));
                self.0.events += 1;
                StatementResult::Affected(1)
            }
            "SELECT pg_catalog.pg_notify($1, '')" => {
                self.0.notifications.push(value(s, 0, Type::TEXT));
                StatementResult::Affected(1)
            }
            other => panic!("unexpected control DAO statement: {other}"),
        }
    }
}
