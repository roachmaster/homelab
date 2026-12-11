//! Offline regression tests for Codex Slice 2 confirmation review Findings 2 & 3.

use super::kernel_dual_write::{on_cancel, on_review_claim, on_worker_claim, on_worker_stop};
use super::worker::{Claim, RenewStatus, WorkerApi};
use crate::boot::DatabaseSessionFactory;
use crate::config::PgConfig;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, SessionClient, SessionProvider, Statement, StatementClient,
    StatementKind, StatementResult, TransactionBody, TransactionClient, TransactionMode,
};
use crate::publication_store_adapter::PgPublicationStore;
use crate::review_store::PgReviewStore;
use crate::tx::Tx;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use forge_core::provider::Factory;
use forge_work::publication::publication::PublicationClaimPort;
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::parse_work_config;
use forge_work::work_requests::CancelRequest;
use forge_work::worker::review_ports::ReviewStorePort;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

#[derive(Clone)]
pub(super) struct FakeHead {
    pub(super) correlation_id: Uuid,
    pub(super) parent_correlation_id: Option<Uuid>,
    pub(super) owner_id: String,
    pub(super) project_alias: String,
    pub(super) lifecycle_kind: String,
    pub(super) visibility_boundary: String,
    pub(super) current_stage: String,
    pub(super) status: String,
    pub(super) assigned_queue: Option<String>,
    pub(super) lease_holder: Option<String>,
    pub(super) lease_token: Option<Uuid>,
    pub(super) lease_expires_at: Option<DateTime<Utc>>,
    pub(super) version: i64,
    pub(super) last_seq: i64,
    pub(super) overview: Value,
    pub(super) ts: DateTime<Utc>,
}

impl FakeHead {
    fn to_row(&self) -> DatabaseRow {
        let none_str: Option<String> = None;
        let none_ts: Option<DateTime<Utc>> = None;
        DatabaseRow::fixture(vec![
            FixtureColumn::new("correlation_id", Type::UUID, &self.correlation_id),
            FixtureColumn::new(
                "parent_correlation_id",
                Type::UUID,
                &self.parent_correlation_id,
            ),
            FixtureColumn::new("owner_id", Type::TEXT, &self.owner_id),
            FixtureColumn::new("project_alias", Type::TEXT, &self.project_alias),
            FixtureColumn::new("lifecycle_kind", Type::TEXT, &self.lifecycle_kind),
            FixtureColumn::new("visibility_boundary", Type::TEXT, &self.visibility_boundary),
            FixtureColumn::new("current_stage", Type::TEXT, &self.current_stage),
            FixtureColumn::new("status", Type::TEXT, &self.status),
            FixtureColumn::new("assigned_queue", Type::TEXT, &self.assigned_queue),
            FixtureColumn::new("lease_holder", Type::TEXT, &self.lease_holder),
            FixtureColumn::new("lease_token", Type::UUID, &self.lease_token),
            FixtureColumn::new(
                "lease_expires_at",
                Type::TIMESTAMPTZ,
                &self.lease_expires_at,
            ),
            FixtureColumn::new("version", Type::INT8, &self.version),
            FixtureColumn::new("last_seq", Type::INT8, &self.last_seq),
            FixtureColumn::new("policy_digest", Type::TEXT, &none_str),
            FixtureColumn::new("overview", Type::JSONB, &self.overview),
            FixtureColumn::new("created_at", Type::TIMESTAMPTZ, &self.ts),
            FixtureColumn::new("updated_at", Type::TIMESTAMPTZ, &self.ts),
            FixtureColumn::new("completed_at", Type::TIMESTAMPTZ, &none_ts),
        ])
    }
}

#[derive(Default)]
pub(super) struct StatefulKernelSql {
    pub(super) coding_task_recipes: Mutex<BTreeMap<Uuid, Value>>,
    pub(super) attempt_leases: Mutex<BTreeMap<Uuid, DateTime<Utc>>>,
    pub(super) review_leases: Mutex<BTreeMap<Uuid, DateTime<Utc>>>,
    pub(super) review_updated_at: Mutex<BTreeMap<Uuid, DateTime<Utc>>>,
    pub(super) next_review_claim_job: Mutex<Option<Value>>,
    pub(super) next_review_finish_receipt: Mutex<Option<Value>>,
    pub(super) next_publish_receipt: Mutex<Option<Value>>,
    pub(super) next_renew_deadline_json: Mutex<Option<Value>>,
    pub(super) heads: Mutex<BTreeMap<Uuid, FakeHead>>,
    pub(super) lease_expiry_writes: Mutex<Vec<(Uuid, Option<DateTime<Utc>>)>>,
    pub(super) recorded: Mutex<Vec<(String, Vec<String>)>>,
}

pub(super) struct StatefulHandle<'a>(pub(super) &'a StatefulKernelSql);

pub(super) struct ArcStatefulSession(pub(super) Arc<StatefulKernelSql>);

impl StatementClient for ArcStatefulSession {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        StatefulHandle(&self.0).execute(stmt)
    }
}

impl SessionClient for ArcStatefulSession {
    fn transaction(
        &mut self,
        _mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut h = StatefulHandle(&self.0);
        let mut tx = Tx::new(&mut h);
        body(&mut tx)
    }
}

pub(super) struct ArcStatefulProvider(pub(super) Arc<StatefulKernelSql>);

impl SessionProvider for ArcStatefulProvider {
    fn acquire(&self) -> Result<Box<dyn SessionClient>, AdapterError> {
        Ok(Box::new(ArcStatefulSession(self.0.clone())))
    }
}

fn extract_dt_from_debug(dbg: &str) -> Option<DateTime<Utc>> {
    let trimmed = dbg.trim().trim_matches('"');
    let inner = trimmed
        .strip_prefix("Some(")
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(trimmed)
        .trim_matches('"');
    DateTime::parse_from_rfc3339(inner)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn extract_uuid_from_debug(dbg: &str) -> Option<Uuid> {
    let trimmed = dbg.trim().trim_matches('"');
    if let Ok(u) = Uuid::parse_str(trimmed) {
        return Some(u);
    }
    if let Some(inner) = trimmed
        .strip_prefix("Some(")
        .and_then(|s| s.strip_suffix(')'))
    {
        return Uuid::parse_str(inner.trim_matches('"')).ok();
    }
    None
}

fn extract_str_from_debug(dbg: &str) -> String {
    dbg.trim().trim_matches('"').to_string()
}

impl StatementClient for StatefulHandle<'_> {
    fn execute(&mut self, stmt: Statement<'_>) -> Result<StatementResult, AdapterError> {
        let sql = stmt.sql.to_string();
        let params: Vec<String> = stmt.parameters.iter().map(|p| format!("{p:?}")).collect();
        self.0
            .recorded
            .lock()
            .unwrap()
            .push((sql.clone(), params.clone()));
        let reply = |rows: Vec<DatabaseRow>| -> StatementResult {
            if stmt.kind == StatementKind::OptionalRow {
                StatementResult::OptionalRow(rows.into_iter().next())
            } else {
                StatementResult::Rows(rows)
            }
        };

        if sql.contains("set_config") || sql.contains("pg_advisory_xact_lock") {
            return Ok(StatementResult::Affected(1));
        }

        if sql.contains("to_regprocedure") {
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "exists",
                Type::BOOL,
                &true,
            )])]));
        }

        if sql.contains("forge_coding_worker_api.renew_status") {
            let status = "renewed".to_string();
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "renew_status",
                Type::TEXT,
                &status,
            )])]));
        }

        if sql.contains("forge_coding_worker_api.renew_deadline") {
            let val = self.0.next_renew_deadline_json.lock().unwrap().clone();
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "renew_deadline",
                Type::JSONB,
                &val,
            )])]));
        }

        if sql.contains("forge_coding_worker_api.renew(") {
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "renew",
                Type::BOOL,
                &true,
            )])]));
        }

        if sql.contains("forge_coding_reconciler_api.review_claim") {
            let val = self.0.next_review_claim_job.lock().unwrap().clone();
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "review_claim",
                Type::JSONB,
                &val,
            )])]));
        }

        if sql.contains("forge_coding_reconciler_api.review_renew") {
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "review_renew",
                Type::BOOL,
                &true,
            )])]));
        }

        if sql.contains("forge_coding_reconciler_api.review_finish") {
            let review_id = extract_uuid_from_debug(&params[0]).unwrap();
            // Legacy review_finish clears coding_reviews.lease_expires_at = NULL.
            self.0.review_leases.lock().unwrap().remove(&review_id);
            let val = self.0.next_review_finish_receipt.lock().unwrap().clone();
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "review_finish",
                Type::JSONB,
                &val,
            )])]));
        }

        if sql.contains("forge_coding_worker_api.publish") {
            let attempt_id = extract_uuid_from_debug(&params[0]).unwrap();
            // Legacy publish clears coding_attempts.lease_expires_at = NULL.
            self.0.attempt_leases.lock().unwrap().remove(&attempt_id);
            let val = self.0.next_publish_receipt.lock().unwrap().clone();
            return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                "publish",
                Type::JSONB,
                &val,
            )])]));
        }

        if sql.contains("FROM forge_agent.coding_reviews") && sql.contains("updated_at") {
            let review_id = extract_uuid_from_debug(&params[0]).unwrap();
            let map = self.0.review_updated_at.lock().unwrap();
            if let Some(ts) = map.get(&review_id).copied() {
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "updated_at",
                    Type::TIMESTAMPTZ,
                    &ts,
                )])]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("FROM forge_agent.coding_attempts") && sql.contains("lease_expires_at") {
            let attempt_id = extract_uuid_from_debug(&params[0]).unwrap();
            let leases = self.0.attempt_leases.lock().unwrap();
            if let Some(exp) = leases.get(&attempt_id).copied() {
                let exp_opt = Some(exp);
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "lease_expires_at",
                    Type::TIMESTAMPTZ,
                    &exp_opt,
                )])]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("FROM forge_agent.coding_reviews") && sql.contains("lease_expires_at") {
            let review_id = extract_uuid_from_debug(&params[0]).unwrap();
            let leases = self.0.review_leases.lock().unwrap();
            if let Some(exp) = leases.get(&review_id).copied() {
                let exp_opt = Some(exp);
                let worker_opt: Option<String> = None;
                return Ok(reply(vec![DatabaseRow::fixture(vec![
                    FixtureColumn::new("lease_expires_at", Type::TIMESTAMPTZ, &exp_opt),
                    FixtureColumn::new("worker_id", Type::TEXT, &worker_opt),
                ])]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("FROM forge_agent.coding_tasks") && sql.contains("pinned_recipe") {
            let task_id = params.iter().rev().find_map(|p| extract_uuid_from_debug(p));
            let map = self.0.coding_task_recipes.lock().unwrap();
            if let Some(recipe) = task_id.and_then(|id| map.get(&id)) {
                return Ok(reply(vec![DatabaseRow::fixture(vec![FixtureColumn::new(
                    "pinned_recipe",
                    Type::JSONB,
                    recipe,
                )])]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("FROM forge_kernel.orchestrations") && sql.contains("WHERE correlation_id")
        {
            let corr = extract_uuid_from_debug(&params[0]).expect("correlation_id uuid param");
            let heads = self.0.heads.lock().unwrap();
            if let Some(h) = heads.get(&corr) {
                return Ok(reply(vec![h.to_row()]));
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("INSERT INTO forge_kernel.orchestrations") {
            let corr = extract_uuid_from_debug(&params[0]).unwrap();
            let parent = extract_uuid_from_debug(&params[1]);
            let owner = extract_str_from_debug(&params[2]);
            let project = extract_str_from_debug(&params[3]);
            let kind = extract_str_from_debug(&params[4]);
            let boundary = extract_str_from_debug(&params[5]);
            let stage = extract_str_from_debug(&params[6]);
            let status = extract_str_from_debug(&params[7]);
            let overview = json!({"seeded": true});
            let assigned_queue = params[8]
                .trim()
                .strip_prefix("Some(\"")
                .and_then(|s| s.strip_suffix("\")"))
                .map(str::to_string);
            let head = FakeHead {
                correlation_id: corr,
                parent_correlation_id: parent,
                owner_id: owner,
                project_alias: project,
                lifecycle_kind: kind,
                visibility_boundary: boundary,
                current_stage: stage,
                status,
                assigned_queue,
                lease_holder: None,
                lease_token: None,
                lease_expires_at: None,
                version: 1,
                last_seq: 1,
                overview,
                ts: Utc::now(),
            };
            self.0.heads.lock().unwrap().insert(corr, head);
            return Ok(StatementResult::Affected(1));
        }

        if sql.contains("UPDATE forge_kernel.orchestrations")
            && sql.contains("SET visibility_boundary = 'external'")
        {
            let target_id = extract_uuid_from_debug(&params[1]).unwrap();
            let mut heads = self.0.heads.lock().unwrap();
            let mut affected = 0u64;
            for h in heads.values_mut() {
                if (h.correlation_id == target_id || h.parent_correlation_id == Some(target_id))
                    && h.visibility_boundary == "internal"
                {
                    h.visibility_boundary = "external".into();
                    affected += 1;
                }
            }
            return Ok(StatementResult::Affected(affected));
        }

        if sql.contains("UPDATE forge_kernel.orchestrations")
            && (sql.contains("SET lease_expires_at = GREATEST(lease_expires_at")
                || sql.contains("SET lease_expires_at = $1"))
        {
            let next_exp = extract_dt_from_debug(&params[0]).expect("lease_expires_at param");
            let corr = extract_uuid_from_debug(&params[1]).expect("correlation_id param");
            let tok = extract_uuid_from_debug(&params[2]).expect("lease_token param");
            let uses_greatest = sql.contains("GREATEST(lease_expires_at");
            let mut heads = self.0.heads.lock().unwrap();
            if let Some(h) = heads.get_mut(&corr) {
                if h.status == "leased" && h.lease_token == Some(tok) {
                    let updated = if uses_greatest {
                        h.lease_expires_at.map_or(next_exp, |cur| cur.max(next_exp))
                    } else {
                        next_exp
                    };
                    h.lease_expires_at = Some(updated);
                    self.0
                        .lease_expiry_writes
                        .lock()
                        .unwrap()
                        .push((corr, Some(updated)));
                    return Ok(reply(vec![h.to_row()]));
                }
            }
            return Ok(reply(vec![]));
        }

        if sql.contains("UPDATE forge_kernel.orchestrations") {
            let updates_lease_exp = sql.contains("lease_expires_at = $6");
            let corr_idx = if updates_lease_exp { 11 } else { 10 };
            let corr = extract_uuid_from_debug(&params[corr_idx]).unwrap();
            let mut heads = self.0.heads.lock().unwrap();
            if let Some(h) = heads.get_mut(&corr) {
                h.current_stage = extract_str_from_debug(&params[0]);
                h.status = extract_str_from_debug(&params[1]);
                h.lease_token = extract_uuid_from_debug(&params[4]);
                if updates_lease_exp {
                    let exp = extract_dt_from_debug(&params[5]);
                    h.lease_expires_at = exp;
                    self.0.lease_expiry_writes.lock().unwrap().push((corr, exp));
                }
                h.version += 1;
                h.last_seq += 1;
                return Ok(StatementResult::Affected(1));
            }
            return Ok(StatementResult::Affected(0));
        }

        if sql.contains("FROM forge_kernel.sub_events") {
            return Ok(reply(vec![]));
        }

        if sql.contains("INSERT INTO forge_kernel.sub_events") {
            return Ok(StatementResult::Affected(1));
        }

        Ok(StatementResult::Affected(1))
    }
}

impl TransactionClient for StatefulKernelSql {
    fn execute(
        &self,
        _mode: TransactionMode,
        body: &mut TransactionBody<'_>,
    ) -> Result<(), AdapterError> {
        let mut h = StatefulHandle(self);
        let mut tx = Tx::new(&mut h);
        body(&mut tx)
    }
}

pub(super) fn external_pinned_recipe() -> Value {
    json!({
        "version": 2,
        "backend": "muse",
        "model": "external-runner",
        "resource_profile": "forge-external-db-v2",
        "mode": "implement"
    })
}

pub(super) fn sample_external_claim(task_id: Uuid, recipe: Value) -> Claim {
    let deadline = (Utc::now() + chrono::Duration::seconds(300)).to_rfc3339();
    Claim {
        task_id: task_id.to_string(),
        project_alias: "homelab".into(),
        base_revision: "c885d26dcf16cf59aa7bf14229971d537f5a09c9".into(),
        mode: "implement".into(),
        agent_profile: "retired-muse-v1".into(),
        prompt: "p".into(),
        acceptance_criteria: "a".into(),
        recipe,
        attempt_id: Uuid::new_v4(),
        attempt_token: Uuid::new_v4(),
        worker_id: "worker-ext-1".into(),
        incarnation: Uuid::new_v4(),
        lease_expires_at: deadline.clone(),
        deadline_at: deadline,
        unit_name: "unit-ext-1".into(),
        task_kind: "feature".into(),
        defect: None,
        resume_workspace_digest: None,
        resume_attempt_id: None,
        plan_decision_id: None,
        feedback_id: None,
        feedback_sha256: None,
        repair_source_review_id: None,
        repair_candidate_commit: None,
        scope_plan_decision_id: None,
        parent_task_id: None,
        workflow_id: None,
        workflow_review_id: None,
        review_target_sha256: None,
        workflow_feedback_review_id: None,
        workflow_feedback_sha256: None,
    }
}

#[test]
fn confirm_finding2_review_claim_first_touch_classifies_external_task_from_pinned_recipe_and_never_downgrades(
) {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(task_id, external_pinned_recipe());

    // Native forge_coding_reconciler_api.review_claim JSON carries NONE of
    // visibility_boundary, pinned_recipe, resource_profile, or agent_profile.
    let native_review_job = json!({
        "review_id": review_id.to_string(),
        "task_id": task_id.to_string(),
        "attempt_id": Uuid::new_v4().to_string(),
        "project_alias": "homelab",
        "phase": "local",
        "lease_token": lease_token.to_string(),
        "status": "checking"
    });

    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_review_claim(
            &mut tx,
            true,
            "leo",
            "reconciler-1",
            &native_review_job,
            Utc::now() + Duration::seconds(60),
        )
        .unwrap();
    }

    let heads = state.heads.lock().unwrap();
    let parent = heads
        .get(&task_id)
        .expect("parent CodingTask head must be seeded");
    let child = heads
        .get(&review_id)
        .expect("child PeerReview head must be seeded");
    assert_eq!(
        parent.visibility_boundary, "external",
        "review_claim as first touch on a pre-Slice-2 external task must seed parent as external"
    );
    assert_eq!(
        child.visibility_boundary, "external",
        "review_claim as first touch on a pre-Slice-2 external task must seed child PeerReview as external"
    );
}

#[test]
fn confirm_finding2_retired_catalog_profile_resolves_external_from_coding_tasks_pinned_recipe() {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    state
        .coding_task_recipes
        .lock()
        .unwrap()
        .insert(task_id, external_pinned_recipe());

    // Current catalog only has internal codex-author; historical alias `retired-muse-v1` is absent.
    let cfg = parse_work_config(&json!({
        "owner": "leo",
        "allowed_projects": ["homelab"],
        "allowed_modes": ["plan", "review", "implement"],
        "profiles": {
            "codex-author": {
                "backend": "codex",
                "model": "gpt-5",
                "resource_profile": "forge-coding-v10",
                "branch": "feature/codex"
            }
        }
    }))
    .unwrap();
    let store = PgWorkStore::new(
        state.clone(),
        "leo",
        vec!["homelab".into()],
        10,
        ReviewPolicy::agent_defaults(),
    )
    .with_recipe_catalog(&cfg)
    .unwrap()
    .with_kernel_dual_write(true);

    let req = CancelRequest {
        project_alias: "homelab".into(),
        task_id,
        expected_revision: 1,
        idempotency_key: "cancel-retired-ext-1".into(),
        actor: Actor {
            kind: ActorKind::Operator,
            id: "leo".into(),
        },
        cause: None,
    };
    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_cancel(
            &mut tx,
            &store,
            &req,
            "implement",
            "retired-muse-v1",
            "operator_request",
            Uuid::new_v4(),
        )
        .unwrap();
    }

    let heads = state.heads.lock().unwrap();
    let head = heads.get(&task_id).expect("seeded head must exist");
    assert_eq!(
        head.visibility_boundary, "external",
        "retired/absent catalog profile must fall back to coding_tasks.pinned_recipe and classify as external"
    );
}

#[test]
fn confirm_finding2_later_evidence_promotes_earlier_default_seeded_head_and_children_without_downgrade(
) {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let ts = Utc::now();

    // Pre-existing heads that were earlier seeded with default `internal` visibility due to missing evidence.
    state.heads.lock().unwrap().insert(
        task_id,
        FakeHead {
            correlation_id: task_id,
            parent_correlation_id: None,
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "coding_task".into(),
            visibility_boundary: "internal".into(),
            current_stage: "implement".into(),
            status: "queued".into(),
            assigned_queue: Some("coding.retired-muse-v1".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"seeded": true, "mode": "implement", "agent_profile": "retired-muse-v1"}),
            ts,
        },
    );
    state.heads.lock().unwrap().insert(
        review_id,
        FakeHead {
            correlation_id: review_id,
            parent_correlation_id: Some(task_id),
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "peer_review".into(),
            visibility_boundary: "internal".into(),
            current_stage: "local".into(),
            status: "queued".into(),
            assigned_queue: Some("review.verify".into()),
            lease_holder: None,
            lease_token: None,
            lease_expires_at: None,
            version: 1,
            last_seq: 1,
            overview: json!({"task_id": task_id.to_string(), "phase": "local"}),
            ts,
        },
    );

    // Later hook arrives carrying the pinned external recipe -> must promote parent AND child to external!
    let ext_claim = sample_external_claim(task_id, external_pinned_recipe());
    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_worker_stop(&mut tx, true, "leo", &ext_claim, "stopped", "interrupted").unwrap();
    }
    {
        let heads = state.heads.lock().unwrap();
        assert_eq!(
            heads[&task_id].visibility_boundary, "external",
            "later external evidence must reclassify previously seeded internal head to external"
        );
        assert_eq!(
            heads[&review_id].visibility_boundary, "external",
            "promoting parent head to external must also repair child PeerReview visibility"
        );
    }

    // A later hook carrying internal evidence must NEVER downgrade external -> internal.
    let internal_claim = sample_external_claim(
        task_id,
        json!({"version": 2, "backend": "codex", "model": "gpt-5", "resource_profile": "forge-coding-v10", "mode": "implement"}),
    );
    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_worker_stop(
            &mut tx,
            true,
            "leo",
            &internal_claim,
            "stopped",
            "interrupted",
        )
        .unwrap();
    }
    let heads = state.heads.lock().unwrap();
    assert_eq!(
        heads[&task_id].visibility_boundary, "external",
        "reclassification must be strictly monotonic and never downgrade external -> internal"
    );
    assert_eq!(heads[&review_id].visibility_boundary, "external");
}

#[test]
fn confirm_finding3_worker_claim_persists_exact_sql_lease_expiry_without_ttl_rounding() {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    // Sub-second authoritative expiry from SQL (microsecond precision matching PG timestamptz).
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let sql_exp =
        DateTime::from_timestamp_micros(base_us + 12_123_456).expect("microsecond timestamp");
    let sql_exp_str = sql_exp.to_rfc3339_opts(SecondsFormat::Micros, true);
    let mut claim = sample_external_claim(
        task_id,
        json!({"version": 2, "backend": "codex", "model": "gpt-5", "resource_profile": "forge-coding-v10", "mode": "implement"}),
    );
    claim.agent_profile = "codex".into();
    claim.lease_expires_at = sql_exp_str.clone();
    claim.deadline_at = sql_exp_str;

    {
        let mut h = StatefulHandle(&state);
        let mut tx = Tx::new(&mut h);
        on_worker_claim(&mut tx, true, "leo", &claim).unwrap();
    }

    let heads = state.heads.lock().unwrap();
    let stored = heads[&task_id]
        .lease_expires_at
        .expect("claimed head must have lease_expires_at");
    assert_eq!(
        stored, sql_exp,
        "coding claim mirror must persist the exact SQL-returned lease_expires_at without whole-second TTL rounding (stored={stored}, sql={sql_exp})"
    );
}

#[test]
fn confirm_finding3_worker_renew_status_with_progress_uses_sql_extended_expiry_not_stale_claim_deadline(
) {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let attempt_id = Uuid::new_v4();
    let attempt_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");
    // Original claim had a tight 5-second deadline.
    let initial_exp = now + Duration::seconds(5);
    let initial_str = initial_exp.to_rfc3339_opts(SecondsFormat::Micros, true);

    let mut claim = sample_external_claim(
        task_id,
        json!({"version": 2, "backend": "codex", "model": "gpt-5", "resource_profile": "forge-coding-v10", "mode": "implement"}),
    );
    claim.agent_profile = "codex".into();
    claim.attempt_id = attempt_id;
    claim.attempt_token = attempt_token;
    claim.lease_expires_at = initial_str.clone();
    claim.deadline_at = initial_str;

    // Seed an already-leased kernel head at initial_exp.
    state.heads.lock().unwrap().insert(
        task_id,
        FakeHead {
            correlation_id: task_id,
            parent_correlation_id: None,
            owner_id: "leo".into(),
            project_alias: "homelab".into(),
            lifecycle_kind: "coding_task".into(),
            visibility_boundary: "internal".into(),
            current_stage: "implement".into(),
            status: "leased".into(),
            assigned_queue: Some("coding.codex".into()),
            lease_holder: Some("worker-ext-1".into()),
            lease_token: Some(attempt_token),
            lease_expires_at: Some(initial_exp),
            version: 2,
            last_seq: 2,
            overview: json!({"mode": "implement"}),
            ts: now,
        },
    );

    // SQL renew_status with progress signal extended deadline_at under migration 0045,
    // persisting authoritative lease_expires_at = now + 54.321987s in coding_attempts.
    let sql_extended_exp = now + Duration::milliseconds(54_321) + Duration::microseconds(987);
    state
        .attempt_leases
        .lock()
        .unwrap()
        .insert(attempt_id, sql_extended_exp);

    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(ArcStatefulProvider(state.clone())),
    )
    .with_kernel_dual_write(true);
    let mut worker = WorkerApi::new(factory.create().unwrap());
    let status = worker
        .renew_status(&claim, Some("checkpoint"))
        .expect("renew_status with progress must succeed");
    assert_eq!(status, RenewStatus::Renewed);

    let after_progress = state.heads.lock().unwrap()[&task_id]
        .lease_expires_at
        .expect("renewed head must retain lease_expires_at");
    assert_eq!(
        after_progress, sql_extended_exp,
        "renew_status with progress must mirror exact SQL-extended lease_expires_at (got={after_progress}, sql={sql_extended_exp})"
    );

    // Also verify boolean renew() and renew_deadline() take exact SQL lease_expires_at.
    let sql_renew_exp = now + Duration::milliseconds(77_654) + Duration::microseconds(321);
    state
        .attempt_leases
        .lock()
        .unwrap()
        .insert(attempt_id, sql_renew_exp);
    assert!(worker.renew(&claim).unwrap());
    assert_eq!(
        state.heads.lock().unwrap()[&task_id].lease_expires_at,
        Some(sql_renew_exp),
        "boolean WorkerApi::renew must mirror exact SQL lease_expires_at"
    );

    let sql_deadline_exp = now + Duration::milliseconds(93_210) + Duration::microseconds(111);
    let extended_deadline =
        (now + Duration::seconds(600)).to_rfc3339_opts(SecondsFormat::Micros, true);
    state
        .attempt_leases
        .lock()
        .unwrap()
        .insert(attempt_id, sql_deadline_exp);
    *state.next_renew_deadline_json.lock().unwrap() = Some(json!({
        "status": "renewed",
        "deadline_at": extended_deadline,
        "extended": true
    }));
    let rd = worker
        .renew_deadline(&claim, Some("output"))
        .unwrap()
        .expect("renew_deadline payload");
    assert_eq!(rd.status, RenewStatus::Renewed);
    assert_eq!(
        state.heads.lock().unwrap()[&task_id].lease_expires_at,
        Some(sql_deadline_exp),
        "WorkerApi::renew_deadline must mirror exact SQL lease_expires_at"
    );
}

#[test]
fn confirm_finding3_review_claim_and_review_renew_use_exact_sql_expiry_not_fixed_ttl() {
    let state = Arc::new(StatefulKernelSql::default());
    let task_id = Uuid::new_v4();
    let review_id = Uuid::new_v4();
    let lease_token = Uuid::new_v4();
    let base_us = (Utc::now().timestamp_micros() / 1_000_000) * 1_000_000;
    let now = DateTime::from_timestamp_micros(base_us).expect("microsecond timestamp");

    let sql_claim_exp = now + Duration::milliseconds(43_210) + Duration::microseconds(987);
    state
        .review_leases
        .lock()
        .unwrap()
        .insert(review_id, sql_claim_exp);
    let review_job = json!({
        "review_id": review_id.to_string(),
        "task_id": task_id.to_string(),
        "attempt_id": Uuid::new_v4().to_string(),
        "project_alias": "homelab",
        "phase": "local",
        "lease_token": lease_token.to_string(),
        "status": "checking"
    });
    *state.next_review_claim_job.lock().unwrap() = Some(review_job.clone());

    let factory = DatabaseSessionFactory::with_provider(
        PgConfig::new("leo"),
        Arc::new(ArcStatefulProvider(state.clone())),
    )
    .with_kernel_dual_write(true);

    let pub_store = PgPublicationStore::with_sessions(factory.clone());
    let claimed = pub_store
        .review_claim("reconciler-1")
        .unwrap()
        .expect("review_claim must return job");
    assert_eq!(
        claimed["review_id"].as_str(),
        Some(review_id.to_string().as_str())
    );
    assert_eq!(
        state.heads.lock().unwrap()[&review_id].lease_expires_at,
        Some(sql_claim_exp),
        "review_claim mirror must persist exact SQL coding_reviews.lease_expires_at"
    );

    // Now review_renew returns boolean true and SQL persists sql_renew_exp (distinct from now + 60s).
    let sql_renew_exp = now + Duration::milliseconds(81_654) + Duration::microseconds(321);
    state
        .review_leases
        .lock()
        .unwrap()
        .insert(review_id, sql_renew_exp);
    let rev_store = PgReviewStore::new(factory);
    assert!(rev_store.review_renew(&review_job).unwrap());
    assert_eq!(
        state.heads.lock().unwrap()[&review_id].lease_expires_at,
        Some(sql_renew_exp),
        "review_renew mirror must persist exact SQL coding_reviews.lease_expires_at instead of fixed relative TTL"
    );
}
