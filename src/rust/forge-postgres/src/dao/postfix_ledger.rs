//! Binds the exact review evidence to the PostgreSQL held read.

use uuid::Uuid;

use crate::io_client::{HeldObservation, HeldQuery, HeldReadClient};

const LEDGER_SQL: &str = "SELECT e.source_digest FROM forge_agent.coding_retry_events e \
    JOIN forge_agent.coding_retry_review_events l ON l.event_id=e.event_id \
    JOIN forge_agent.coding_retry_event_observations o ON o.event_id=e.event_id \
    WHERE(e.owner_id,e.project_alias,e.scope_kind,e.scope_id,e.kind,e.phase_id,e.event_id)=($1,$2,'native_workflow',$3,'infrastructure','infrastructure',$4) \
    AND(e.used,e.attempt_limit,e.status)=(20,20,'exhausted') AND e.source_id=$5 \
    AND(l.review_id,l.reservation_key)=($6,$7) \
    AND(o.owner_id,o.project_alias,o.scope_kind,o.scope_id,o.kind,o.phase_id,o.source_id,o.source_digest,o.observation_kind)=(e.owner_id,e.project_alias,e.scope_kind,e.scope_id,e.kind,e.phase_id,e.source_id,e.source_digest,'failure') \
    AND(SELECT count(*) FROM forge_agent.coding_retry_event_admissions a WHERE a.event_id=e.event_id)=20 \
    FOR SHARE OF e,l,o";

pub(crate) struct PostfixLedgerDao {
    reader: Box<dyn HeldReadClient>,
}

impl PostfixLedgerDao {
    pub(crate) fn new(reader: Box<dyn HeldReadClient>) -> Self {
        Self { reader }
    }

    pub(crate) fn acquire(
        &self,
        owner: &str,
        project: &str,
        workflow_id: Uuid,
        review_id: Uuid,
        event_id: Uuid,
    ) -> Result<Option<HeldObservation>, String> {
        let review_text = review_id.to_string();
        let reservation_key = format!("review-fix.{review_id}");
        self.reader.acquire(HeldQuery {
            sql: LEDGER_SQL,
            parameters: &[
                &owner,
                &project,
                &workflow_id,
                &event_id,
                &review_text,
                &review_id,
                &reservation_key,
            ],
        })
    }
}
