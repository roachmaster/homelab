//! Bindings for saga_external_admission.feature: the real
//! ExternalWorkflowStore over the saga harness's ExternalTx.
//! Admission enrolls a managed plan task, creates its
//! workflow in the plan phase, and enqueues the author
//! assignment with the immutable v2 claim context.

#[path = "saga_harness.rs"]
mod saga_harness;

use std::collections::BTreeMap;
use std::sync::Arc;

use forge_scene::bdd::{ensure, verify, Steps};
use forge_work::external_tx::ExternalTxFactory;
use forge_work::external_workflow::{ExternalProfileInfo, ExternalWorkflowStore};
use forge_work::flow_config::{
    ExternalWorkflowPolicy, NativePolicyRef, RecipeCatalog, ResolvedRecipe, EXTERNAL_POLICY_ID,
};
use serde_json::{json, Value};
use uuid::Uuid;

use saga_harness::{shared_db, ExternalSagaTxFactory, SharedDb};

const FEATURE: &str = include_str!("../features/saga_external_admission.feature");
const PROJECT: &str = "homelab";
const AUTHOR: &str = "muse-db-primary";
const REVIEWER: &str = "codex-reviewer";
const NATIVE_DIGEST: &str = "58a3f1c876630627ee01220b0d45524557cf3f4f685993f027ee31d9fe52d523";

struct SagaCatalog;

impl RecipeCatalog for SagaCatalog {
    fn resolve(&self, profile: &str, mode: &str) -> Result<ResolvedRecipe, String> {
        if profile == REVIEWER {
            Ok(ResolvedRecipe {
                resource_profile: "forge-coding-v10".to_string(),
                policy_digest: NATIVE_DIGEST.to_string(),
                backend: "codex".to_string(),
                document: json!({"backend": "codex", "mode": mode, "model": "codex-primary"}),
                digest: format!("reviewer-{mode}"),
            })
        } else {
            Ok(ResolvedRecipe {
                resource_profile: EXTERNAL_POLICY_ID.to_string(),
                policy_digest: "author-policy".to_string(),
                backend: "external-db".to_string(),
                document: json!({"backend": "external-db", "mode": mode, "model": "external"}),
                digest: format!("author-{mode}"),
            })
        }
    }
}

fn external_store(db: &SharedDb) -> ExternalWorkflowStore {
    let policy = ExternalWorkflowPolicy::new(
        AUTHOR,
        REVIEWER,
        3,
        3,
        true,
        "merge",
        "forge-external-autonomy-v1",
    )
    .expect("policy fixture is valid");
    let mut policies = BTreeMap::new();
    policies.insert(PROJECT.to_string(), policy);
    let mut profiles = BTreeMap::new();
    profiles.insert(
        AUTHOR.to_string(),
        ExternalProfileInfo {
            execution_enabled: true,
            branch: Some("feature/muse".to_string()),
        },
    );
    ExternalWorkflowStore::new(
        "saga-harness".to_string(),
        policies,
        Arc::new(SagaCatalog),
        NativePolicyRef {
            policy_id: "forge-coding-v10".to_string(),
            policy_digest: NATIVE_DIGEST.to_string(),
        },
        Arc::new(ExternalSagaTxFactory { db: db.clone() }),
        profiles,
        "content-v2".to_string(),
        false,
        None,
        None,
        None,
    )
}

#[derive(Default)]
struct World {
    db: Option<SharedDb>,
    task_id: Option<Uuid>,
    assignment: Option<Uuid>,
    admit_refused: bool,
    tick_changed: Option<bool>,
}

impl World {
    fn db(&self) -> SharedDb {
        self.db.clone().expect("world assembled")
    }
    fn seed_task(&mut self, profile: &str) {
        let db = self.db();
        let task_id = Uuid::new_v4();
        self.task_id = Some(task_id);
        db.lock().unwrap_or_else(|p| p.into_inner()).tasks.insert(
            task_id.to_string(),
            json!({
                "id": task_id.to_string(),
                "project_alias": PROJECT,
                "agent_profile": profile,
                "mode": "plan",
                "status": "queued",
                "latest_attempt_id": Value::Null,
                "prompt": "Write the plan for the saga harness.",
                "acceptance_criteria": "The plan is complete.",
                "revision": 1,
            }),
        );
    }
    fn admit(&mut self) -> Result<(), String> {
        let db = self.db();
        let store = external_store(&db);
        let factory = ExternalSagaTxFactory { db: db.clone() };
        let task_id = self.task_id.expect("task seeded");
        let result = factory.run(false, &mut |tx| {
            store
                .admit(tx, PROJECT, task_id)
                .map(|id| json!(id.to_string()))
        });
        match result {
            Ok(value) => {
                self.assignment = value.as_str().and_then(|s| Uuid::parse_str(s).ok());
                Ok(())
            }
            Err(_) => {
                self.admit_refused = true;
                Ok(())
            }
        }
    }
}

fn steps() -> Steps<World> {
    Steps::new()
        .given("the saga harness can assemble an in-memory Forge from boot memory doubles", |w: &mut World, _| {
            w.db = Some(shared_db());
            Ok(())
        })
        .given("the store can hold a queued plan task for the external author", |w: &mut World, _| {
            w.seed_task(AUTHOR);
            Ok(())
        })
        .given("the store can hold a queued plan task for another agent profile", |w: &mut World, _| {
            w.seed_task("agy-primary");
            Ok(())
        })
        .given("the external workflow admits the task", |w: &mut World, _| w.admit())
        .given("the external workflow can admit the task", |w: &mut World, _| w.admit())
        .when("the external workflow admits the task", |w: &mut World, _| w.admit())
        .when("discovery runs", |w: &mut World, _| {
            let db = w.db();
            let store = external_store(&db);
            let factory = ExternalSagaTxFactory { db: db.clone() };
            factory
                .run(false, &mut |tx| store.discover(tx).map(|_| Value::Null))
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .when("the external workflow ticks", |w: &mut World, _| {
            let store = external_store(&w.db());
            w.tick_changed = Some(store.run_once().map_err(|e| e.to_string())?);
            Ok(())
        })
        .then("a workflow exists in phase plan", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.workflows.len() == 1, "expected exactly one workflow")?;
            let workflow = db.workflows.values().next().expect("one workflow");
            ensure(workflow["phase"] == json!("plan"), "workflow not in plan phase")?;
            ensure(
                workflow["root_task_id"] == json!(w.task_id.expect("task").to_string()),
                "workflow root is not the seeded task",
            )?;
            ensure(
                workflow["author_profile"] == json!(AUTHOR),
                "workflow author profile mismatch",
            )
        })
        .then("the author assignment carries the v2 claim context for the plan stage", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.assignments.len() == 1, "expected exactly one assignment")?;
            let assignment = db.assignments.values().next().expect("one assignment");
            let context: Value = serde_json::from_str(
                assignment["context"].as_str().expect("context stored"),
            )
            .map_err(|e| e.to_string())?;
            ensure(context["version"] == json!(2), "context is not v2")?;
            ensure(context["stage"] == json!("plan"), "context stage is not plan")?;
            ensure(
                context["request_prompt"] == json!("Write the plan for the saga harness."),
                "context lost the request prompt",
            )?;
            let workflow = db.workflows.values().next().expect("one workflow");
            ensure(
                context["workflow_id"] == workflow["workflow_id"],
                "context workflow id does not match the workflow",
            )
        })
        .then("the assignment instructions name the author's feature branch", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let assignment = db.assignments.values().next().expect("one assignment");
            let context: Value = serde_json::from_str(
                assignment["context"].as_str().expect("context stored"),
            )
            .map_err(|e| e.to_string())?;
            let instructions = context["instructions"].as_str().unwrap_or("");
            ensure(
                instructions.contains("Assigned branch: feature/muse."),
                "instructions do not name the feature branch",
            )
        })
        .then("the event stream shows the admission checkpoint", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let found = db.events.iter().any(|e| {
                e["kind"] == json!("checkpoint")
                    && e["payload"]["summary"]
                        == json!("External author assignment admitted to automatic independent review.")
            });
            ensure(found, "admission checkpoint event missing")
        })
        .then("no workflow is created", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.workflows.is_empty(), "a workflow was created")
        })
        .then("no assignment exists", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.assignments.is_empty(), "an assignment was created")
        })
        .then("the admission is refused", |w: &mut World, _| {
            ensure(w.admit_refused, "admission was not refused")
        })
        .then("nothing changes", |w: &mut World, _| {
            ensure(w.tick_changed == Some(false), "the tick changed something")
        })
        .then("the workflow is still in phase plan", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            let workflow = db.workflows.values().next().expect("one workflow");
            ensure(workflow["phase"] == json!("plan"), "workflow left the plan phase")
        })
        .then("exactly one assignment exists", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(db.assignments.len() == 1, "assignment count changed")
        })
}

#[test]
fn saga_external_admission_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("saga_external_admission.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 3);
}
