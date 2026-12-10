//! Offline regression tests for Codex Slice 2 confirmation review Findings 2 & 3.

use super::kernel_dual_write::{on_cancel, on_review_claim, on_worker_stop};
use super::worker::Claim;
use crate::error::AdapterError;
use crate::io_client::{
    DatabaseRow, FixtureColumn, Statement, StatementClient, StatementKind, StatementResult,
    TransactionBody, TransactionClient, TransactionMode,
};
use crate::tx::Tx;
use crate::work_store::{PgWorkStore, ReviewPolicy};
use chrono::{DateTime, Utc};
use forge_work::work_actors::{Actor, ActorKind};
use forge_work::work_config::parse_work_config;
use forge_work::work_requests::CancelRequest;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio_postgres::types::Type;
use uuid::Uuid;

#[derive(Clone)]
struct FakeHead {
    correlation_id: Uuid,
    parent_correlation_id: Option<Uuid>,
    owner_id: String,
    project_alias: String,
    lifecycle_kind: String,
    visibility_boundary: String,
    current_stage: String,
    status: String,
    assigned_queue: Option<String>,
    lease_holder: Option<String>,
    lease_token: Option<Uuid>,
    lease_expires_at: Option<DateTime<Utc>>,
    version: i64,
    last_seq: i64,
    overview: Value,
    ts: DateTime<Utc>,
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
struct StatefulKernelSql {
    coding_task_recipes: Mutex<BTreeMap<Uuid, Value>>,
    heads: Mutex<BTreeMap<Uuid, FakeHead>>,
    recorded: Mutex<Vec<(String, Vec<String>)>>,
}

struct StatefulHandle<'a>(&'a StatefulKernelSql);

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

        if sql.contains("set_config") {
            return Ok(StatementResult::Affected(1));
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
            let head = FakeHead {
                correlation_id: corr,
                parent_correlation_id: parent,
                owner_id: owner,
                project_alias: project,
                lifecycle_kind: kind,
                visibility_boundary: boundary,
                current_stage: stage,
                status,
                assigned_queue: Some("review.verify".into()),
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

        if sql.contains("UPDATE forge_kernel.orchestrations") {
            let corr = extract_uuid_from_debug(&params[11]).unwrap();
            let mut heads = self.0.heads.lock().unwrap();
            if let Some(h) = heads.get_mut(&corr) {
                h.current_stage = extract_str_from_debug(&params[0]);
                h.status = extract_str_from_debug(&params[1]);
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

fn external_pinned_recipe() -> Value {
    json!({
        "version": 2,
        "backend": "muse",
        "model": "external-runner",
        "resource_profile": "forge-external-db-v2",
        "mode": "implement"
    })
}

fn sample_external_claim(task_id: Uuid, recipe: Value) -> Claim {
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
        on_review_claim(&mut tx, true, "leo", "reconciler-1", &native_review_job).unwrap();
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
