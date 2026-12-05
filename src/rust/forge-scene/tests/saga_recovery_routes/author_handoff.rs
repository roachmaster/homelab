//! Drive recovered quota work through the same coordinator factory as the runner.

use super::{attempt_id, native, receipt_id, task_id, workflow_id, World};
use crate::saga_harness::{lock_db, shared_db, SagaTxFactory};
use forge_work::execution_policy::sha256_canonical;
use forge_work::operator_dtos::{AuthorHandoff, MAX_REVISION};
use forge_work::pinned_recipe::PinnedRecipe;
use forge_work::work_error::WorkError;
use forge_work::workflow::{CoordinatorConfig, WorkflowCoordinator};
use forge_work::workflow_factory::WorkflowStoreFactory;
use forge_work::workflow_policy::{
    CatalogProfile, NativePolicyMatcher, ProjectWorkflowPolicy, WorkflowCatalog,
};
use serde_json::{json, Value};
use uuid::Uuid;

#[derive(Clone)]
struct Profiles;
impl WorkflowCatalog for Profiles {
    fn profile(&self, alias: &str) -> Option<CatalogProfile> {
        let (backend, model, target) = match alias {
            "agy-author" => (
                "antigravity",
                "gemini-primary",
                Some("codex-author".to_owned()),
            ),
            "codex-author" | "codex-reviewer" => ("codex", "codex-primary", None),
            _ => return None,
        };
        Some(CatalogProfile {
            execution_enabled: true,
            backend: backend.into(),
            model: model.into(),
            backup_models: vec![],
            quota_handoff_profile: target,
        })
    }
    fn resolve(
        &self,
        alias: &str,
        mode: &str,
        matcher: &NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        let p = self.profile(alias)?;
        let value = json!({"version":2,"backend":p.backend,"model":p.model,"resource_profile":"forge-coding-v10","mode":mode,
            "generation_token_limit":null,"policy_digest":"a".repeat(64)});
        PinnedRecipe::parse(&value, &sha256_canonical(&value), matcher).ok()
    }
    fn resolve_backup(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: &NativePolicyMatcher<'_>,
    ) -> Option<PinnedRecipe> {
        None
    }
}

fn command() -> AuthorHandoff {
    AuthorHandoff::new("homelab", task_id(), 3, Some(attempt_id()), attempt_id()).unwrap()
}

fn fixture() -> (World, WorkflowCoordinator) {
    let world = World {
        db: Some(shared_db()),
        result: None,
    };
    world.seed_quota(false);
    let policy = ProjectWorkflowPolicy::new("agy-author", "codex-reviewer", 3, false).unwrap();
    let snapshot = policy.snapshot(&Profiles, &json!({}), &native).unwrap();
    let config = CoordinatorConfig {
        owner: "owner".into(),
        allowed_projects: vec!["homelab".into()],
        allowed_modes: ["plan", "review", "implement"].map(str::to_owned).into(),
        max_pending: 8,
        profiles: ["agy-author", "codex-author", "codex-reviewer"]
            .iter()
            .map(|name| (name.to_string(), Profiles.profile(name).unwrap()))
            .collect(),
        project_workflows: vec![("homelab".into(), policy)],
        repair_policy: json!({}),
        workflow_policy_compatibility: "strict-defaults-v1".into(),
    };
    let shared = world.db();
    let factory = WorkflowStoreFactory::with_author_handoff(config, Profiles, native, || {
        Ok(SagaTxFactory { db: shared.clone() })
    })
    .unwrap();
    let mut db = lock_db(&shared);
    db.handoff_schema = true;
    db.workflow_tx_owner = Some("owner".into());
    let workflow = db.workflows.get_mut(&workflow_id().to_string()).unwrap();
    workflow["policy_digest"] = snapshot["policy_digest"].clone();
    workflow["snapshot"] = snapshot.clone();
    let source = &snapshot["recipes"]["author_plan"];
    let task = db.tasks.get_mut(&task_id().to_string()).unwrap();
    task["owner_id"] = json!("owner");
    task["updated_at"] = json!("2026-11-27T01:01:00Z");
    task["pinned_recipe"] = source["recipe"].clone();
    task["recipe_digest"] = source["digest"].clone();
    let attempt = db.attempts.get_mut(&attempt_id().to_string()).unwrap();
    attempt["owner_id"] = json!("owner");
    attempt["project_alias"] = json!("homelab");
    attempt["attempt_id"] = json!(attempt_id());
    attempt["pinned_recipe"] = source["recipe"].clone();
    attempt["recipe_digest"] = source["digest"].clone();
    let receipt = db.receipts.get_mut(&receipt_id().to_string()).unwrap();
    receipt["owner_id"] = json!("owner");
    receipt["project_alias"] = json!("homelab");
    receipt["receipt_id"] = json!(receipt_id());
    receipt["created_at"] = json!("2026-11-27T01:05:00+00:00");
    receipt["workspace_digest"] = json!("c".repeat(64));
    db.readiness = vec![json!({"projects":["homelab"],"profiles":[
        {"alias":"codex-author","backend":"codex","model":"codex-primary","modes":["plan","implement"]},
        {"alias":"codex-reviewer","backend":"codex","model":"codex-primary","modes":["review"]}]})];
    drop(db);
    (
        world,
        WorkflowCoordinator::new(factory.create(), "fixture-worker", 1),
    )
}

#[test]
fn coordinator_transfers_stopped_work_once_and_replays_its_original_receipt() {
    let (world, coordinator) = fixture();
    let shared = world.db();
    let before = lock_db(&shared).clone();
    coordinator.run_once(0.0).unwrap();
    let after = lock_db(&shared).clone();
    let task = &after.tasks[&task_id().to_string()];
    assert_eq!(task["agent_profile"], "codex-author");
    assert_eq!(task["status"], "queued");
    assert_eq!(task["revision"], 4);
    assert_eq!(task["resume_workspace_digest"], "c".repeat(64));
    assert_eq!(after.attempts, before.attempts);
    assert_eq!(after.receipts, before.receipts);
    assert_eq!(after.retry_events, before.retry_events);
    assert_eq!(after.job_notifications, 1);
    assert_eq!(after.actions.len(), 1);
    let action = after.actions.values().next().unwrap();
    assert_eq!(
        action["intent"]["effective_snapshot"]["reviewer_profile"],
        "codex-reviewer"
    );
    assert_eq!(
        action["intent"]["reconciliation_receipt_id"],
        json!(receipt_id())
    );
    assert_eq!(after.event_kinds(task_id()), ["resumed", "checkpoint"]);
    coordinator.run_once(1.0).unwrap();
    let replay = coordinator.store.handoff_author(&command()).unwrap();
    assert_eq!(replay, action["finish_receipt"]["receipt"]);
    let other = AuthorHandoff {
        quota_source_attempt_id: Uuid::new_v4(),
        ..command()
    };
    assert_eq!(
        coordinator.store.handoff_author(&other),
        Err(WorkError::rejected(409, "idempotency_conflict"))
    );
    let db = lock_db(&shared);
    assert_eq!(db.tasks, after.tasks);
    assert_eq!(db.events, after.events);
    assert_eq!(db.actions, after.actions);
    assert_eq!(db.job_notifications, 1);
}

#[test]
fn replay_refuses_partial_or_unbound_receipts_without_requeueing_the_task() {
    let (world, coordinator) = fixture();
    coordinator.run_once(0.0).unwrap();
    let shared = world.db();
    let after = lock_db(&shared).clone();
    let (id, saved) = after.actions.iter().next().unwrap();
    for (path, bad) in [
        ("/status", json!("leased")),
        ("/finish_receipt", Value::Null),
        ("/finish_receipt/intent_sha256", json!("a".repeat(64))),
        ("/finish_receipt/receipt/task_id", json!(Uuid::new_v4())),
        ("/finish_receipt/receipt/revision", json!(77)),
        (
            "/finish_receipt/receipt/recipe_digest",
            json!("b".repeat(64)),
        ),
        ("/intent/source_revision", json!(i64::MAX)),
        ("/intent/source_revision", json!(MAX_REVISION)),
    ] {
        let mut row = saved.clone();
        *row.pointer_mut(path).unwrap() = bad;
        if path.starts_with("/intent/") {
            row["finish_receipt"]["intent_sha256"] = json!(sha256_canonical(&row["intent"]));
        }
        lock_db(&shared).actions.insert(id.clone(), row);
        assert_eq!(
            coordinator.store.handoff_author(&command()),
            Err(WorkError::rejected(409, "reconcile_required")),
            "{path}"
        );
        let db = lock_db(&shared);
        assert_eq!(db.actions.len(), 1);
        assert_eq!(db.events, after.events);
        assert_eq!(db.tasks, after.tasks);
        assert_eq!(db.job_notifications, 1);
    }
}

#[test]
fn stopped_writer_and_eligible_target_are_required_before_ownership_changes() {
    let (world, coordinator) = fixture();
    let shared = world.db();
    let before = lock_db(&shared).clone();
    let receipt = receipt_id().to_string();
    lock_db(&shared).receipts.get_mut(&receipt).unwrap()["stop_proof"]["scope_stopped"] =
        json!(false);
    coordinator.run_once(0.0).unwrap();
    assert_eq!(lock_db(&shared).tasks, before.tasks);
    *lock_db(&shared) = before.clone();
    lock_db(&shared).readiness.clear();
    assert_eq!(
        coordinator.store.handoff_author(&command()),
        Err(WorkError::rejected(503, "unavailable"))
    );
    let db = lock_db(&shared);
    assert_eq!(db.job_notifications, 0);
    assert!(db.actions.is_empty());
    assert!(db.events.is_empty());
    assert_eq!(db.tasks, before.tasks);
    assert_eq!(db.retry_events, before.retry_events);
}

#[test]
fn selection_uses_latest_scoped_stop_and_missing_role_rolls_back_inserted_action() {
    let (world, coordinator) = fixture();
    let shared = world.db();
    let initial = lock_db(&shared).clone();
    let original = initial.receipts[&receipt_id().to_string()].clone();
    for (scope, value) in [
        ("owner_id", "other-owner"),
        ("project_alias", "other-project"),
    ] {
        let mut foreign = original.clone();
        let id = Uuid::new_v4();
        foreign[scope] = json!(value);
        foreign["receipt_id"] = json!(id);
        foreign["created_at"] = json!("2026-11-28T00:00:00Z");
        foreign["workspace_digest"] = json!("f".repeat(64));
        lock_db(&shared).receipts.insert(id.to_string(), foreign);
    }
    lock_db(&shared).denied_workflow_roles.push((
        workflow_id(),
        "codex-reviewer".into(),
        "review".into(),
    ));
    assert_eq!(
        coordinator.store.handoff_author(&command()),
        Err(WorkError::rejected(403, "denied"))
    );
    {
        let mut db = lock_db(&shared);
        assert!(db.actions.is_empty() && db.events.is_empty());
        assert_eq!(db.job_notifications, 0);
        assert_eq!(db.tasks, initial.tasks);
        db.denied_workflow_roles.clear();
        let id = Uuid::from_u128(700);
        let mut newest = original;
        newest["receipt_id"] = json!(id);
        newest["created_at"] = json!("2026-11-26T23:00:00-03:00");
        newest["workspace_digest"] = json!("d".repeat(64));
        db.receipts.insert(id.to_string(), newest);
    }
    coordinator.run_once(1.0).unwrap();
    let db = lock_db(&shared);
    let task = &db.tasks[&task_id().to_string()];
    assert_eq!(task["resume_workspace_digest"], "d".repeat(64));
    assert_eq!(
        db.actions.values().next().unwrap()["intent"]["reconciliation_receipt_id"],
        json!(Uuid::from_u128(700))
    );
    assert_eq!(db.job_notifications, 1);
}

#[test]
fn replay_rejects_a_rehashed_change_to_the_frozen_independent_reviewer() {
    let (world, coordinator) = fixture();
    coordinator.run_once(0.0).unwrap();
    let shared = world.db();
    let mut db = lock_db(&shared);
    let action = db.actions.values_mut().next().unwrap();
    let effective = &mut action["intent"]["effective_snapshot"];
    effective["reviewer_profile"] = json!("new-reviewer");
    effective.as_object_mut().unwrap().remove("policy_digest");
    effective["policy_digest"] = json!(sha256_canonical(effective));
    action["finish_receipt"]["intent_sha256"] = json!(sha256_canonical(&action["intent"]));
    let before = db.clone();
    drop(db);
    assert_eq!(
        coordinator.store.handoff_author(&command()),
        Err(WorkError::rejected(409, "reconcile_required"))
    );
    let db = lock_db(&shared);
    assert_eq!(db.actions, before.actions);
    assert_eq!(db.tasks, before.tasks);
    assert_eq!(db.events, before.events);
    assert_eq!(db.job_notifications, 1);
}

#[test]
fn historical_approval_without_a_request_remains_effective_and_corrupt_revision_is_refused() {
    use forge_work::agent_handoff::AgentHandoffProvider;
    use forge_work::model_route::AuthorHandoffPort;
    let (world, coordinator) = fixture();
    coordinator.run_once(0.0).unwrap();
    let shared = world.db();
    let provider = AgentHandoffProvider::new(
        Box::new(SagaTxFactory { db: shared.clone() }),
        Box::new(Profiles),
        Box::new(native),
        "owner".into(),
    );
    let workflow = lock_db(&shared).workflows[&workflow_id().to_string()].clone();
    let source = workflow["snapshot"].clone();
    let selected = provider.effective(&workflow, &source).unwrap();
    let mut db = lock_db(&shared);
    let action = db.actions.values_mut().next().unwrap();
    action["intent"].as_object_mut().unwrap().remove("request");
    action["finish_receipt"]["intent_sha256"] = json!(sha256_canonical(&action["intent"]));
    drop(db);
    assert_eq!(provider.effective(&workflow, &source).unwrap(), selected);
    // A scoped historical authorization can be read without proving that a new
    // explicit request is identical to one with no stored request identity.
    assert_eq!(
        coordinator.store.handoff_author(&command()),
        Err(WorkError::rejected(409, "idempotency_conflict"))
    );
    let mut db = lock_db(&shared);
    let action = db.actions.values_mut().next().unwrap();
    action["intent"]["source_revision"] = json!(i64::MAX);
    action["finish_receipt"]["intent_sha256"] = json!(sha256_canonical(&action["intent"]));
    drop(db);
    assert_eq!(
        provider.effective(&workflow, &source),
        Err(WorkError::rejected(409, "reconcile_required"))
    );
    assert_eq!(lock_db(&shared).job_notifications, 1);
}

fn seal(snapshot: &mut Value) {
    snapshot.as_object_mut().unwrap().remove("policy_digest");
    snapshot["policy_digest"] = json!(sha256_canonical(snapshot));
}

#[test]
fn historical_model_route_must_connect_the_frozen_author_to_the_handoff() {
    use forge_work::execution_policy::{MODEL_ROUTE_POLICY, MODEL_ROUTE_PREFIX};
    let (world, coordinator) = fixture();
    coordinator.run_once(0.0).unwrap();
    let shared = world.db();
    let mut db = lock_db(&shared);
    let workflow = db.workflows.get_mut(&workflow_id().to_string()).unwrap();
    let routed = workflow["snapshot"].clone();
    let mut original = routed.clone();
    for entry in ["author_plan", "author_implement"] {
        let item = &mut original["recipes"][entry];
        item["recipe"]["model"] = json!("prior-model");
        item["digest"] = json!(sha256_canonical(&item["recipe"]));
    }
    seal(&mut original);
    workflow["policy_digest"] = original["policy_digest"].clone();
    workflow["snapshot"] = original.clone();
    let (handoff_id, action) = db.actions.iter_mut().next().unwrap();
    let handoff_id = handoff_id.clone();
    action["intent"]["original_snapshot_sha256"] = original["policy_digest"].clone();
    action["finish_receipt"]["intent_sha256"] = json!(sha256_canonical(&action["intent"]));
    let expected = action["finish_receipt"]["receipt"].clone();
    let prior = Uuid::new_v4();
    let intent = json!({"policy":MODEL_ROUTE_POLICY,"owner":"owner","project_alias":"homelab",
        "workflow_id":workflow_id(),"task_id":task_id(),"source_attempt_id":prior,
        "model":"gemini-primary","original_snapshot_sha256":original["policy_digest"],"effective_snapshot":routed});
    let route_id = Uuid::new_v4().to_string();
    db.actions.insert(route_id.clone(),json!({"action_id":route_id,"status":"completed","kind":"decide","owner_id":"owner",
        "workflow_id":workflow_id(),"project_alias":"homelab","source_key":format!("{MODEL_ROUTE_PREFIX}{prior}"),
        "intent":intent,"finish_receipt":{"intent_sha256":sha256_canonical(&intent),"status":"provider_model_routed",
        "receipt":{"task_id":task_id(),"status":"queued"}}}));
    drop(db);
    assert_eq!(
        coordinator.store.handoff_author(&command()).unwrap(),
        expected
    );

    // Both saved steps agree on the altered reviewer, while the immutable
    // workflow still names the original one. Rehash every edited document.
    let mut db = lock_db(&shared);
    let saved = db.actions.get_mut(&handoff_id).unwrap();
    for key in ["source_snapshot", "effective_snapshot"] {
        saved["intent"][key]["reviewer_profile"] = json!("someone-else");
        seal(&mut saved["intent"][key]);
    }
    let altered = saved["intent"]["source_snapshot"].clone();
    saved["intent"]["source_snapshot_sha256"] = altered["policy_digest"].clone();
    saved["finish_receipt"]["intent_sha256"] = json!(sha256_canonical(&saved["intent"]));
    let route = db.actions.get_mut(&route_id).unwrap();
    route["intent"]["effective_snapshot"] = altered;
    route["finish_receipt"]["intent_sha256"] = json!(sha256_canonical(&route["intent"]));
    let before = db.clone();
    drop(db);
    assert_eq!(
        coordinator.store.handoff_author(&command()),
        Err(WorkError::rejected(409, "reconcile_required"))
    );
    let db = lock_db(&shared);
    assert_eq!(db.actions, before.actions);
    assert_eq!(db.tasks, before.tasks);
    assert_eq!(db.job_notifications, 1);
}
