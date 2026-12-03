use serde_json::Value;
use uuid::Uuid;

use forge_core::provider::Factory;

use forge_work::work_error::WorkError;
use forge_work::workflow_tx::{WorkflowTx, WorkflowTxFactory};

use crate::error::AdapterError;
use crate::factory::PgSessionFactory;
use crate::work_common::work_err;

use super::sql_binding::{refs, Params};
use super::{WorkflowTxImpl, MARKER};

pub struct PgWorkflowTxFactory {
    factory: PgSessionFactory,
    owner: String,
    allowed_projects: Vec<String>,
    transition_store: Option<crate::work_store::PgWorkStore>,
}

impl PgWorkflowTxFactory {
    pub fn new(factory: PgSessionFactory, owner: String, allowed_projects: Vec<String>) -> Self {
        Self {
            factory,
            owner,
            allowed_projects,
            transition_store: None,
        }
    }

    /// Bind the normal writer catalog without opening a connection.
    pub fn with_transitions(
        mut self,
        store: crate::work_store::PgWorkStore,
    ) -> Result<Self, WorkError> {
        if store.owner != self.owner || store.allowed_projects != self.allowed_projects {
            return Err(WorkError::store("Workflow transition scope mismatch"));
        }
        self.transition_store = Some(store);
        Ok(self)
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn allowed_projects(&self) -> &[String] {
        &self.allowed_projects
    }
}

impl WorkflowTxFactory for PgWorkflowTxFactory {
    fn run(
        &self,
        read_only: bool,
        body: &mut dyn FnMut(&mut dyn WorkflowTx) -> Result<Value, WorkError>,
    ) -> Result<Value, WorkError> {
        let mut session = self.factory.create().map_err(work_err)?;
        let slot: std::cell::RefCell<Option<WorkError>> = std::cell::RefCell::new(None);
        let owner = self.owner.clone();
        let allowed = self.allowed_projects.clone();
        let out = session.in_tx(|tx| {
            if read_only {
                tx.call_void("SET TRANSACTION READ ONLY", &[])?;
            }
            tx.call_void("SET LOCAL lock_timeout='5s'", &[])?;
            tx.call_void("SET LOCAL statement_timeout='10s'", &[])?;
            let scope = tx.scope_id();
            let mut handle = WorkflowTxImpl {
                tx,
                owner: &owner,
                allowed_projects: &allowed,
                transition_store: self.transition_store.as_ref(),
                scope,
            };
            match body(&mut handle) {
                Ok(value) => Ok(value),
                Err(error) => {
                    *slot.borrow_mut() = Some(error);
                    Err(AdapterError::Protocol(MARKER.to_string()))
                }
            }
        });
        match out {
            Ok(value) => Ok(value),
            Err(adapter) => match slot.into_inner() {
                Some(error) => Err(error),
                None => Err(work_err(adapter)),
            },
        }
    }

    fn native_timeout_candidates(
        &self,
        retry_events: bool,
        native_digests: &[String],
    ) -> Result<Vec<Value>, WorkError> {
        let author = if self.handoff_available()? {
            "coalesce(forge_agent.coding_workflow_author_handoff(w.workflow_id)->'intent'->>'target_profile',w.snapshot->>'author_profile')"
        } else {
            "w.snapshot->>'author_profile'"
        };
        let sql = format!(
            "SELECT to_jsonb(s) FROM (SELECT t.project_alias, t.id, t.revision, r.receipt_id, a.attempt_id \
              FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w \
              ON(w.owner_id,w.project_alias,w.workflow_id)=(t.owner_id,t.project_alias,t.workflow_id) \
              JOIN forge_agent.coding_attempts a ON(a.owner_id,a.project_alias,a.task_id,a.attempt_id)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id) \
              JOIN forge_agent.coding_reconciliation_receipts r ON(r.owner_id,r.project_alias,r.task_id,r.attempt_id,r.task_revision)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id,t.revision) \
              WHERE t.owner_id=$1 AND t.project_alias=ANY($2) AND t.workflow_required AND t.mode='implement' \
              AND t.status IN('needs_reconcile','failed') AND w.phase IN('implement','repair','escalated') \
              AND(w.enabled OR w.phase='escalated') \
              AND(w.phase<>'escalated' OR w.escalation_reason IN('Agent stopped: needs_reconcile','Agent stopped: failed')) \
              AND t.cancelled_at IS NULL AND t.workflow_review_id IS NULL AND a.result_sha256 IS NULL \
              AND a.phase='stopped' AND NOT a.reservation_active AND a.lease_expires_at IS NULL \
              AND a.finished_at>=a.deadline_at AND r.created_at>=a.deadline_at \
              AND a.pinned_recipe->>'policy_digest'=ANY($3) \
              AND t.agent_profile={author} \
              AND EXISTS(SELECT 1 FROM forge_agent.coding_events e WHERE(e.owner_id,e.project_alias,e.task_id)=(t.owner_id,t.project_alias,t.id) \
                AND e.event_kind='needs_reconcile' AND e.payload->>'attempt_id'=a.attempt_id::text \
                AND e.payload->>'reason' IN('deadline_exceeded','stopped_without_publication') AND e.created_at>=a.deadline_at) \
              AND NOT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions x WHERE x.workflow_id=w.workflow_id \
                 AND x.kind='decide' AND (x.source_key='native-deadline-retry:'||a.attempt_id::text \
                   OR($4 AND x.source_key LIKE 'native-deadline-retry:%'))) \
              ORDER BY r.created_at DESC LIMIT 64) s"
        );
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
            Box::new(native_digests.to_vec()),
            Box::new(!retry_events),
        ];
        self.scan_rows(&sql, &params)
    }

    fn peer_verdict_candidates(&self) -> Result<Vec<Value>, WorkError> {
        let sql = "SELECT to_jsonb(s) FROM (SELECT r.workflow_review_id, r.target_sha256, r.source_revision, t.project_alias, a.attempt_id, a.result_sha256 \
              FROM forge_agent.coding_workflow_reviews r JOIN forge_agent.coding_workflows w USING(workflow_id) \
              JOIN forge_agent.coding_tasks t ON(t.owner_id,t.project_alias,t.id)=(r.owner_id,r.project_alias,r.reviewer_task_id) \
              JOIN forge_agent.coding_attempts a ON(a.owner_id,a.project_alias,a.task_id,a.attempt_id)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id) \
              WHERE r.owner_id=$1 AND r.project_alias=ANY($2) AND r.target_kind='code' AND r.status='escalated' \
              AND w.phase='escalated' AND NOT w.enabled AND w.escalation_reason=$3 AND t.status='awaiting_review' \
              AND a.phase='stopped' AND NOT a.reservation_active AND a.lease_expires_at IS NULL AND a.result_sha256 IS NOT NULL \
              AND NOT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions x WHERE x.workflow_id=w.workflow_id AND x.source_key LIKE 'peer-verdict-replay:%') \
              ORDER BY r.updated_at DESC LIMIT 64) s";
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
            Box::new(forge_work::workflow::PEER_WIRE_ERROR.to_string()),
        ];
        self.scan_rows(sql, &params)
    }

    fn preparation_candidates(&self) -> Result<Vec<Value>, WorkError> {
        let sql = "SELECT to_jsonb(s) FROM (SELECT t.project_alias, t.id, t.revision, q.review_id, q.reconciliation_receipt_id FROM forge_agent.coding_tasks t \
              JOIN forge_agent.coding_workflows w USING(workflow_id) JOIN forge_agent.coding_reviews q \
              ON(q.owner_id,q.project_alias,q.task_id,q.attempt_id)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id) \
              WHERE t.owner_id=$1 AND t.project_alias=ANY($2) AND t.workflow_required AND t.parent_task_id IS NOT NULL \
              AND t.mode='implement' AND t.status='awaiting_review' AND t.cancelled_at IS NULL \
              AND w.phase='escalated' AND NOT w.enabled AND w.escalation_reason='publication_command_failed' \
              AND q.status='handoff' AND q.phase='local' AND q.reason='publication_command_failed' AND q.candidate_commit IS NULL \
              AND q.verification->'checks_passed'='false'::jsonb AND q.verification->'checks'='[]'::jsonb \
              AND q.verification->'cleanup_confirmed'='true'::jsonb AND q.source_revision=t.revision \
              AND q.finish_token IS NOT NULL AND q.finish_receipt->>'status'='handoff' \
              AND q.finish_receipt->'outcome'->>'reason'='publication_command_failed' \
              AND q.infrastructure_retries<coalesce((SELECT(b.policy->>'max_infrastructure_retries')::integer FROM forge_agent.coding_review_budget b WHERE(b.owner_id,b.project_alias,b.root_task_id)=(w.owner_id,w.project_alias,w.root_task_id)),(w.snapshot->'repair_policy'->>'max_infrastructure_retries')::integer) \
              ORDER BY q.updated_at DESC LIMIT 64) s";
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
        ];
        self.scan_rows(sql, &params)
    }

    fn readiness_candidates(&self) -> Result<Vec<Value>, WorkError> {
        let sql = "SELECT to_jsonb(s) FROM (SELECT t.project_alias, t.id, t.revision, q.review_id, r.receipt_id FROM forge_agent.coding_tasks t \
              JOIN forge_agent.coding_workflows w USING(workflow_id) JOIN forge_agent.coding_reviews q \
              ON(q.owner_id,q.project_alias,q.task_id,q.attempt_id)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id) \
              JOIN forge_agent.coding_reconciliation_receipts r ON(r.owner_id,r.project_alias,r.task_id,r.attempt_id,r.task_revision)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id,t.revision) \
              WHERE t.owner_id=$1 AND t.project_alias=ANY($2) AND t.workflow_required AND t.parent_task_id IS NOT NULL \
              AND t.status='awaiting_review' AND t.cancelled_at IS NULL AND w.phase='escalated' AND NOT w.enabled \
              AND q.phase='local' AND q.status='handoff' AND q.candidate_commit IS NULL AND q.source_revision=t.revision \
              AND q.reason IN('review_unavailable','workspace_busy') AND w.escalation_reason=q.reason \
              AND q.infrastructure_retries IN((w.snapshot->'repair_policy'->>'max_infrastructure_retries')::integer, \
                coalesce((SELECT(b.policy->>'max_infrastructure_retries')::integer FROM forge_agent.coding_review_budget b WHERE(b.owner_id,b.project_alias,b.root_task_id)=(w.owner_id,w.project_alias,w.root_task_id)),(w.snapshot->'repair_policy'->>'max_infrastructure_retries')::integer)) \
              AND q.infrastructure_retries>0 AND r.created_at>q.updated_at AND r.workspace_digest=q.workspace_digest \
              AND q.finish_token IS NOT NULL AND q.finish_receipt->>'status'='handoff' \
              AND q.finish_receipt->'outcome'->'verification'->'checks'='[]'::jsonb \
              AND NOT EXISTS(SELECT 1 FROM forge_agent.coding_workflow_actions a WHERE a.workflow_id=w.workflow_id AND a.source_key LIKE 'source-readiness-delivery:%') \
              ORDER BY r.created_at DESC LIMIT 64) s";
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
        ];
        self.scan_rows(sql, &params)
    }

    fn quota_candidates(&self) -> Result<Vec<Value>, WorkError> {
        let sql = "SELECT to_jsonb(s) FROM (SELECT t.id, t.project_alias, t.workflow_id, t.latest_attempt_id, t.revision, t.agent_profile, t.pinned_recipe->>'model' AS model, \
              r.receipt_id FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w \
              ON(w.owner_id,w.project_alias,w.workflow_id)=(t.owner_id,t.project_alias,t.workflow_id) \
              JOIN LATERAL(SELECT receipt_id FROM forge_agent.coding_reconciliation_receipts r \
              WHERE(r.owner_id,r.project_alias,r.task_id,r.attempt_id,r.task_revision)=(t.owner_id,t.project_alias,t.id,t.latest_attempt_id,t.revision) \
              ORDER BY r.created_at DESC,r.receipt_id DESC LIMIT 1)r ON true \
              WHERE t.owner_id=$1 AND t.project_alias=ANY($2) AND t.status='quota_blocked' \
              AND t.mode IN('plan','implement') AND t.workflow_review_id IS NULL AND w.enabled \
              AND w.phase IN('plan','plan_revision','implement','repair') ORDER BY t.updated_at,t.id LIMIT 64) s";
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
        ];
        self.scan_rows(sql, &params)
    }

    fn handoff_candidates(
        &self,
        profiles: &[String],
        position: Option<(&str, Uuid)>,
    ) -> Result<Vec<Value>, WorkError> {
        let sql = "SELECT to_jsonb(s) FROM (SELECT t.id, t.project_alias, t.revision, t.latest_attempt_id, t.agent_profile, t.updated_at, \
              t.pinned_recipe->>'model' AS model \
              FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w \
              ON (w.owner_id, w.project_alias, w.workflow_id) = (t.owner_id, t.project_alias, t.workflow_id) \
              WHERE t.owner_id=$1 AND t.project_alias=ANY($2) AND t.agent_profile=ANY($3) \
              AND t.status IN ('quota_blocked','queued') AND t.cancelled_at IS NULL \
              AND t.mode IN ('plan','implement') AND t.workflow_review_id IS NULL \
              AND w.enabled AND w.phase IN ('plan','plan_revision','implement','repair') \
              AND NOT EXISTS (SELECT FROM forge_agent.coding_workflow_actions a \
                WHERE a.workflow_id = w.workflow_id AND a.source_key LIKE 'provider-author-handoff:%') \
              AND ($4::timestamptz IS NULL OR (t.updated_at, t.id) > ($4::timestamptz, $5::uuid)) \
              ORDER BY t.updated_at, t.id LIMIT 64) s";
        let (updated_at, position_id) = match position {
            Some((stamp, id)) => (Some(stamp.to_string()), Some(id)),
            None => (None, None),
        };
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
            Box::new(profiles.to_vec()),
            Box::new(updated_at),
            Box::new(position_id),
        ];
        self.scan_rows(sql, &params)
    }

    fn handoff_available(&self) -> Result<bool, WorkError> {
        let mut session = self.factory.create().map_err(work_err)?;
        session
            .in_tx(|tx| {
                tx.call_bool(
                    "SELECT to_regprocedure('forge_agent.coding_workflow_author_handoff(uuid)') IS NOT NULL AS available",
                    &[],
                )
            })
            .map_err(work_err)
    }

    fn superseding_candidates(&self) -> Result<Vec<Value>, WorkError> {
        let sql = "SELECT to_jsonb(s) FROM (SELECT r.workflow_review_id, r.project_alias \
              FROM forge_agent.coding_workflow_reviews r JOIN forge_agent.coding_workflows w USING (workflow_id) \
              WHERE r.owner_id=$1 AND r.project_alias=ANY($2) AND r.status='escalated' \
              AND w.phase='escalated' AND NOT w.enabled \
              AND w.escalation_reason='Peer review could not safely continue: PeerReviewError' \
              AND r.target_json IS NOT NULL \
              AND NOT EXISTS (SELECT FROM forge_agent.coding_workflow_reviews n \
                WHERE n.supersedes_review_id = r.workflow_review_id) \
              ORDER BY r.updated_at, r.workflow_review_id LIMIT 16) s";
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
        ];
        self.scan_rows(sql, &params)
    }

    fn feedback_recovery_candidates(&self, summaries: &[String]) -> Result<Vec<Value>, WorkError> {
        let sql = "SELECT to_jsonb(s) FROM (SELECT t.project_alias, t.id, t.revision, r.receipt_id, a.attempt_id \
              FROM forge_agent.coding_tasks t JOIN forge_agent.coding_workflows w \
              ON (w.owner_id, w.project_alias, w.workflow_id) = (t.owner_id, t.project_alias, t.workflow_id) \
              JOIN forge_agent.coding_attempts a ON (a.owner_id, a.project_alias, a.task_id, a.attempt_id) = (t.owner_id, t.project_alias, t.id, t.latest_attempt_id) \
              JOIN forge_agent.coding_reconciliation_receipts r ON (r.owner_id, r.project_alias, r.task_id, r.attempt_id, r.task_revision) = (t.owner_id, t.project_alias, t.id, t.latest_attempt_id, t.revision) \
              WHERE t.owner_id=$1 AND t.project_alias=ANY($2) AND t.workflow_required AND t.mode='implement' \
              AND t.status='needs_reconcile' AND t.feedback_id IS NOT NULL AND a.outcome='needs_reconcile' \
              AND a.summary=ANY($3) AND a.phase='stopped' AND NOT a.reservation_active \
              AND a.lease_expires_at IS NULL AND a.result_sha256 IS NULL \
              AND w.phase IN ('implement','repair','escalated') ORDER BY r.created_at DESC LIMIT 64) s";
        let params: Params = vec![
            Box::new(self.owner.clone()),
            Box::new(self.allowed_projects.clone()),
            Box::new(summaries.to_vec()),
        ];
        self.scan_rows(sql, &params)
    }
}

impl PgWorkflowTxFactory {
    /// One read-only scan transaction (the Python _recover_*
    /// passes): statement timeouts as in run(), rows rendered
    /// by the query's own to_jsonb projection.
    fn scan_rows(&self, sql: &str, params: &Params) -> Result<Vec<Value>, WorkError> {
        let mut session = self.factory.create().map_err(work_err)?;
        let rows = session
            .in_tx(|tx| {
                tx.call_void("SET TRANSACTION READ ONLY", &[])?;
                tx.call_void("SET LOCAL lock_timeout='5s'", &[])?;
                tx.call_void("SET LOCAL statement_timeout='10s'", &[])?;
                tx.query_rows(sql, &refs(params))
            })
            .map_err(work_err)?;
        Ok(rows
            .iter()
            .map(|row| row.get::<usize, Option<Value>>(0).unwrap_or(Value::Null))
            .collect())
    }
}
