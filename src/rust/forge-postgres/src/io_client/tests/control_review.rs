//! Storage operations for a standalone review. Decisions, finding overlays,
//! recipe selection and replay are performed by the real work service and DAO.
use super::*;
pub const REVIEW: Uuid = Uuid::from_u128(42);
pub const REPAIR_CHILD: Uuid = Uuid::from_u128(43);
const FEEDBACK: Uuid = Uuid::from_u128(44);

#[derive(Clone, Debug)]
pub struct ReviewProjection {
    pub findings: Value,
    pub pin: Option<(String, Value, String)>,
    pub feedback: Option<Value>,
    pub child: Option<Uuid>,
    pub attestation: Option<Value>,
    pub status: String,
    schedulable: bool,
}
impl ReviewProjection {
    pub(super) fn new(schedulable: bool) -> Self {
        Self {
            findings: json!([{"finding_id":"retained","status":"open"},{"finding_id":"closed","status":"closed"},{"finding_id":"updated","status":"open"}]),
            pin: None,
            feedback: None,
            child: None,
            attestation: None,
            status: "handoff".into(),
            schedulable,
        }
    }
}
const LOCK_REVIEW: &str = "SELECT * FROM forge_agent.coding_reviews WHERE owner_id=$1 AND project_alias=$2 AND task_id=$3 AND review_id=$4 FOR UPDATE";
const CLOSE_REVIEW: &str = "UPDATE forge_agent.coding_reviews SET status='approved', owner_decision=$1, updated_at=clock_timestamp() WHERE review_id=$2";
const QUEUE_APPROVED: &str = "SELECT forge_agent.coding_queue_approved_review($1)::text AS queued";
const SET_FINDINGS: &str = "UPDATE forge_agent.coding_reviews SET findings=$1, status='repair', summary=$2, updated_at=clock_timestamp() WHERE review_id=$3";
const PIN_TASK: &str = "UPDATE forge_agent.coding_tasks SET agent_profile=$1, pinned_recipe=$2, recipe_digest=$3 WHERE owner_id=$4 AND project_alias=$5 AND id=$6";
const MAKE_FEEDBACK: &str =
    "SELECT forge_agent.coding_make_feedback($1,$2,'repair',$3,$4)::text AS feedback_id";
const ATTACH_FEEDBACK: &str =
    "UPDATE forge_agent.coding_reviews SET feedback_id=$1 WHERE review_id=$2";
const SCHEDULE_REPAIR: &str =
    "SELECT forge_agent.coding_schedule_repair($1,$2)::text AS repair_task_id";
const ADVANCE_REVISION: &str = "UPDATE forge_agent.coding_tasks SET revision=$1, updated_at=clock_timestamp() WHERE owner_id=$2 AND project_alias=$3 AND id=$4 AND revision=$5";
const SAVE_RECEIPT: &str = "INSERT INTO forge_agent.coding_control_receipts(owner_id,project_alias,task_id,action,idempotency_key,intent_digest,base_revision,result_revision,receipt_json) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)";
const APPEND_EVENT: &str = "INSERT INTO forge_agent.coding_events(owner_id,project_alias,task_id,sequence,event_kind,payload) SELECT $1,$2,$3,coalesce(max(sequence),0)+1,$4,$5 FROM forge_agent.coding_events WHERE owner_id=$6 AND project_alias=$7 AND task_id=$8";
const NOTIFY: &str = "SELECT pg_catalog.pg_notify($1, '')";

impl Transaction<'_> {
    pub(super) fn review_statement(&mut self, s: &Statement<'_>) -> StatementResult {
        let r = self.0.review.as_mut().unwrap();
        match s.sql {
            LOCK_REVIEW => {
                scoped(s);
                if value::<Uuid>(s, 3, Type::UUID) != REVIEW {
                    return StatementResult::Rows(vec![]);
                }
                row(vec![
                    FixtureColumn::new("attempt_id", Type::UUID, &PLAN_ATTEMPT),
                    FixtureColumn::new("status", Type::TEXT, &r.status),
                    FixtureColumn::new(
                        "verification",
                        Type::JSONB,
                        &json!({"checks_passed":true,"cleanup_confirmed":true}),
                    ),
                    FixtureColumn::new("candidate_commit", Type::TEXT, &"c".repeat(40)),
                    FixtureColumn::new("gate_manifest_sha256", Type::TEXT, &"d".repeat(64)),
                    FixtureColumn::new("findings", Type::JSONB, &r.findings),
                    FixtureColumn::new("verified_finding_ids", Type::JSONB, &json!([])),
                ])
            }
            CLOSE_REVIEW => {
                assert_eq!(value::<Uuid>(s, 1, Type::UUID), REVIEW);
                assert!(r.attestation.replace(value(s, 0, Type::JSONB)).is_none());
                r.status = "approved".into();
                StatementResult::Affected(1)
            }
            QUEUE_APPROVED => {
                assert_eq!(value::<Uuid>(s, 0, Type::UUID), REVIEW);
                assert!(r.attestation.is_some());
                let queued = r.schedulable.then(|| REVIEW.to_string());
                row(vec![FixtureColumn::new("queued", Type::TEXT, &queued)])
            }
            SET_FINDINGS => {
                assert_eq!(value::<Uuid>(s, 2, Type::UUID), REVIEW);
                r.findings = value(s, 0, Type::JSONB);
                r.status = "repair".into();
                StatementResult::Affected(1)
            }
            PIN_TASK => {
                assert_eq!(
                    (
                        value::<String>(s, 3, Type::TEXT),
                        value::<String>(s, 4, Type::TEXT),
                        value::<Uuid>(s, 5, Type::UUID)
                    ),
                    (OWNER.into(), PROJECT.into(), TASK)
                );
                r.pin = Some((
                    value(s, 0, Type::TEXT),
                    value(s, 1, Type::JSONB),
                    value(s, 2, Type::TEXT),
                ));
                StatementResult::Affected(1)
            }
            MAKE_FEEDBACK => {
                assert_eq!(
                    (
                        value::<Uuid>(s, 0, Type::UUID),
                        value::<Uuid>(s, 1, Type::UUID)
                    ),
                    (REVIEW, TASK)
                );
                let feedback = json!({"note":value::<String>(s,2,Type::TEXT),"findings":value::<Value>(s,3,Type::JSONB)});
                assert!(r.feedback.replace(feedback).is_none());
                row(vec![FixtureColumn::new(
                    "feedback_id",
                    Type::TEXT,
                    &FEEDBACK.to_string(),
                )])
            }
            ATTACH_FEEDBACK => {
                assert_eq!(
                    (
                        value::<Uuid>(s, 0, Type::UUID),
                        value::<Uuid>(s, 1, Type::UUID)
                    ),
                    (FEEDBACK, REVIEW)
                );
                assert!(r.feedback.is_some());
                StatementResult::Affected(1)
            }
            SCHEDULE_REPAIR => {
                assert_eq!(
                    (
                        value::<Uuid>(s, 0, Type::UUID),
                        value::<Uuid>(s, 1, Type::UUID)
                    ),
                    (REVIEW, FEEDBACK)
                );
                if !r.schedulable {
                    return StatementResult::Rows(vec![]);
                }
                assert!(r.child.replace(REPAIR_CHILD).is_none());
                row(vec![FixtureColumn::new(
                    "repair_task_id",
                    Type::TEXT,
                    &REPAIR_CHILD.to_string(),
                )])
            }
            ADVANCE_REVISION => {
                assert_eq!(
                    (
                        value::<String>(s, 1, Type::TEXT),
                        value::<String>(s, 2, Type::TEXT),
                        value::<Uuid>(s, 3, Type::UUID)
                    ),
                    (OWNER.into(), PROJECT.into(), TASK)
                );
                if value::<i64>(s, 4, Type::INT8) != self.0.revision {
                    return StatementResult::Affected(0);
                }
                self.0.revision = value(s, 0, Type::INT8);
                StatementResult::Affected(1)
            }
            SAVE_RECEIPT => {
                scoped(s);
                let saved = (
                    value(s, 3, Type::TEXT),
                    value(s, 4, Type::TEXT),
                    value(s, 5, Type::TEXT),
                    value(s, 8, Type::JSONB),
                );
                assert!(self.0.receipt.replace(saved).is_none());
                StatementResult::Affected(1)
            }
            APPEND_EVENT => {
                scoped(s);
                assert_eq!(value::<String>(s, 3, Type::TEXT), "checkpoint");
                self.0.decision_event = Some(value(s, 4, Type::JSONB));
                self.0.events += 1;
                StatementResult::Affected(1)
            }
            NOTIFY => {
                self.0.notifications.push(value(s, 0, Type::TEXT));
                StatementResult::Affected(1)
            }
            sql => panic!("unexpected review statement: {sql}"),
        }
    }
}
