//! Executable scenarios for admission through trusted external merge.
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::json;
#[path = "saga_harness.rs"]
mod saga_harness;
use saga_harness::shared_db;
#[path = "bdd_saga_external_phases/world.rs"]
mod world;
use world::{World, AUTHOR, CANDIDATE_COMMIT};

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the saga harness can assemble an in-memory Forge from boot memory doubles",
            |w: &mut World, _| {
                w.db = Some(shared_db());
                Ok(())
            },
        )
        .given(
            "the external workflow can admit a plan task",
            |w: &mut World, _| w.admit(),
        )
        .when(
            "the author publishes the plan and the source action completes",
            |w: &mut World, _| w.plan_leg(),
        )
        .when("the reviewer approves the plan", |w: &mut World, _| {
            w.publish_verdict("approve");
            w.tick()
        })
        .when("the reviewer revises the plan", |w: &mut World, _| {
            w.publish_verdict("revise");
            w.tick()
        })
        .when(
            "the saga runs through plan approval, preparation, code approval, checks, and merge",
            |w: &mut World, _| w.full_saga(),
        )
        .when(
            "verification completes without confirmed process cleanup",
            |w: &mut World, _| w.verify_with_cleanup("completed", "SUCCESS", Some(false)),
        )
        .when(
            "verification fails without confirmed process cleanup",
            |w: &mut World, _| w.verify_with_cleanup("failed", "FAILURE", Some(false)),
        )
        .then("the workflow is in phase implement", |w: &mut World, _| {
            ensure(
                w.workflow()["phase"] == json!("implement"),
                "the workflow did not reach implement",
            )
        })
        .then(
            "an implementation task is queued for the author",
            |w: &mut World, _| {
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.tasks.values().any(|row| {
                        row["mode"] == json!("implement")
                            && row["status"] == json!("queued")
                            && row["agent_profile"] == json!(AUTHOR)
                    }),
                    "no queued implementation task for the author",
                )
            },
        )
        .then(
            "the workflow is in phase plan revision",
            |w: &mut World, _| {
                ensure(
                    w.workflow()["phase"] == json!("plan_revision"),
                    "the workflow did not enter plan revision",
                )
            },
        )
        .then(
            "a new plan task is queued with the revision counted",
            |w: &mut World, _| {
                let workflow = w.workflow();
                ensure(
                    workflow["plan_revisions"] == json!(1),
                    "the revision was not counted",
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                ensure(
                    db.tasks.values().any(|row| {
                        row["mode"] == json!("plan")
                            && row["status"] == json!("queued")
                            && row["id"] != json!(w.root_task.expect("root").to_string())
                    }),
                    "no new plan task was queued",
                )
            },
        )
        .then("the ordered event stream records a terminal completed event under the workflow correlation id", |w: &mut World, _| w.assert_completion())
        .then("the workflow is completed", |w: &mut World, _| {
            let workflow = w.projection()?;
            ensure(
                workflow["phase"] == json!("completed") && workflow["can_cancel"] == json!(false),
                "the workflow did not complete",
            )
        })
        .then("the root task is completed", |w: &mut World, _| {
            let db = w.db();
            let db = db.lock().unwrap_or_else(|p| p.into_inner());
            ensure(
                db.tasks[&w.root_task.expect("root").to_string()]["status"] == json!("completed"),
                "the root task did not complete",
            )
        })
        .then(
            "the merge receipt names the candidate commit",
            |w: &mut World, _| {
                let workflow = w.workflow();
                ensure(
                    workflow["state"]["merge_receipt"]["merge_commit"] == json!(CANDIDATE_COMMIT),
                    "the merge receipt does not name the candidate",
                )
            },
        )
        .then(
            "the workflow escalates without entering merging",
            |w: &mut World, _| {
                ensure(
                    w.verify_error.is_none(),
                    format!("unexpected tick error: {:?}", w.verify_error),
                )?;
                let workflow = w.workflow();
                let reason = workflow["state"]["escalation_reason"]
                    .as_str()
                    .unwrap_or_default();
                ensure(
                    workflow["phase"] == json!("escalated")
                        && workflow["enabled"] == json!(false)
                        && reason.contains("Workflow input could not be verified"),
                    format!(
                        "expected unbound verification escalation, got phase={} reason={reason}",
                        workflow["phase"]
                    ),
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let merge_actions = db
                    .actions
                    .values()
                    .filter(|row| row["kind"] == json!("merge"))
                    .count();
                ensure(
                    merge_actions == 0,
                    format!("expected 0 merge actions, saw {merge_actions}"),
                )
            },
        )
        .then(
            "the workflow escalates without admitting a repair task",
            |w: &mut World, _| {
                ensure(
                    w.verify_error.is_none(),
                    format!("unexpected verify tick error: {:?}", w.verify_error),
                )?;
                let workflow = w.workflow();
                let reason = workflow["state"]["escalation_reason"]
                    .as_str()
                    .unwrap_or_default();
                ensure(
                    workflow["phase"] == json!("escalated")
                        && workflow["enabled"] == json!(false)
                        && reason.contains("without confirmed process cleanup"),
                    format!(
                        "expected escalated workflow, got phase={} reason={reason}",
                        workflow["phase"]
                    ),
                )?;
                let db = w.db();
                let db = db.lock().unwrap_or_else(|p| p.into_inner());
                let implement_tasks = db
                    .tasks
                    .values()
                    .filter(|row| row["mode"] == json!("implement"))
                    .count();
                ensure(
                    implement_tasks == 1,
                    format!("expected only the initial implement task, saw {implement_tasks}"),
                )?;
                let cancel_actions = db
                    .actions
                    .values()
                    .filter(|row| row["kind"] == json!("cancel"))
                    .count();
                ensure(
                    cancel_actions == 1,
                    format!("expected cleanup cancel action, saw {cancel_actions}"),
                )
            },
        )
}

#[test]
fn saga_external_phases_feature() {
    let report = verify(
        include_str!("../features/saga_external_phases.feature"),
        &steps(),
    )
    .unwrap_or_else(|errors| panic!("saga_external_phases.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 5);
}
