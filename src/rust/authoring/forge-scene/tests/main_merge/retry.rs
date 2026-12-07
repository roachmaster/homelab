//! Retain the confirmed merge and its admission hold through a verified replacement attempt.
use super::{arrange, projections, replay, World as MergeWorld, FEATURE};
use crate::fixture::{Fixture, TASKS};
use forge_core::provider::Factory;
use forge_postgres::{
    boot::main_verification::{build_main_verification, require_main_verification},
    delivery_workers_adapter::PgDeliveryWorkers,
    PgConfig,
};
use forge_scene::bdd::{ensure, verify_scenarios, Steps};
use forge_work::publication::delivery_stores::{DeliveryStorePort, ObservedReleaseCandidate};
use forge_work::publication::external_delivery::ExternalDeliveryStorePort;
use serde_json::{json, Value};
use std::sync::{atomic::AtomicBool, Arc, Mutex};
#[allow(dead_code)]
#[path = "../../../../runtime/forge-work/publication/tests/support/post_merge.rs"]
mod transport;
use transport::{ProviderFactory, Reply, State};

const TITLE: &str = "Unusable main evidence triggers a fresh verification attempt";

#[derive(Default)]
struct Retry {
    merged: MergeWorld,
    observations: Vec<Value>,
    history: Value,
    requests: Arc<Mutex<State>>,
    held: Vec<bool>,
}

fn queue_waiter(f: &Fixture) {
    let db = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    f.rt.block_on(async {
        db.execute(TASKS,&[&&["waiting"][..]]).await.unwrap();
        db.batch_execute("
            INSERT INTO forge_external_workflow.workflows(owner_id,project_alias,root_task_id,active_task_id,
                author_profile,reviewer_profile,policy_digest,snapshot,phase)
                SELECT owner_id,project_alias,id,id,agent_profile,'codex-reviewer',repeat('a',64),'{}','merging'
                FROM forge_agent.coding_tasks WHERE title='waiting';
            INSERT INTO forge_external_workflow.actions(workflow_id,owner_id,project_alias,workflow_revision,kind,source_key,intent)
                SELECT w.workflow_id,w.owner_id,w.project_alias,w.revision,'merge','waiting',jsonb_build_object('fixture','waiting','candidate_commit',repeat('e',40),'candidate_tree',repeat('f',40),
                     'integration_base',repeat('c',40),'gate_manifest_sha256',repeat('e',64),'verification',jsonb_build_object(
                     'result','SUCCESS','cleanup_confirmed',true,'candidate_commit',repeat('e',40),'candidate_tree',repeat('f',40),'gate_manifest_sha256',repeat('e',64)))
                FROM forge_external_workflow.workflows w JOIN forge_agent.coding_tasks t ON t.id=w.root_task_id WHERE t.title='waiting';")
            .await.unwrap();
    });
}

fn run(w: &mut Retry, replies: Vec<Reply>) -> Result<(), String> {
    let f = w.merged.fixture.as_ref().unwrap();
    let db = f.rt.block_on(f.cluster.connect("postgres")).unwrap();
    let store = Arc::new(PgDeliveryWorkers::new(PgConfig {
        host: f.cluster.root.to_string_lossy().into_owned(),
        user: "forge_coding_reconciler".into(),
        ..PgConfig::new("fixture")
    }));
    let mut config = transport::config_for("fixture");
    config.delivery_enabled = true;
    require_main_verification(&config, &store)?;
    let provider = ProviderFactory::new(w.requests.clone(), replies)
        .create()
        .unwrap();
    let mut worker = build_main_verification(
        &config,
        store,
        Box::new(provider),
        None,
        Arc::new(AtomicBool::new(false)),
    )?;
    // Advance only the fixture's polling clock between turns; lease tokens and state are issued by the actual functions.
    for _ in 0..3 {
        ensure(
            worker.run_once().map_err(|e| format!("{e:?}"))?,
            "no claimed verification",
        )?;
        w.observations.push(projections(f, &db));
        w.held.push(
            f.store
                .create()
                .claim("independent-waiter")
                .unwrap()
                .is_none(),
        );
        f.seed("UPDATE forge_agent.post_merge_verifications SET next_poll_at=clock_timestamp() WHERE status='pending'");
    }
    w.history =
        f.rt.block_on(db.query_one(
            "SELECT to_jsonb(r) FROM forge_agent.main_verification_retries r",
            &[],
        ))
        .unwrap()
        .get(0);
    Ok(())
}

#[test]
#[ignore = "protected main requires disposable PostgreSQL 16"]
fn unusable_evidence_retries_the_same_durable_merge_while_admission_is_held() {
    let steps=Steps::<Retry>::new()
        .given("Forge can distinguish a failed required check from missing or stale evidence", |w,_|{
            arrange(&mut w.merged,&[])?;
            replay(&mut w.merged,&[])?;
            queue_waiter(w.merged.fixture.as_ref().unwrap());
            Ok(())
        })
        .when("a runner returns an incomplete receipt or a result for a different verification request",|w,_|{
            run(w,vec![Reply::MissingPhases,Reply::Cancelled,Reply::Passed])
        })
        .then("Forge records why the result was unusable and preserves the existing merge receipt",|w,_|{
            let incomplete=&w.observations[0]["requests"][0]["receipt"];
            ensure(incomplete["retry_after_cleanup"]==true && incomplete["failure_summary"].as_str().is_some_and(|s|s.contains("complete protected receipt")) &&
                &w.history["observation"]==incomplete && w.history["cleanup"]["target_action_id"]==w.history["request"]["action_id"] &&
                w.observations.iter().all(|o|o["receipt"]==w.merged.verified["receipt"] && o["completed_events"]==w.merged.verified["completed_events"]),
                "merge evidence or the frozen reason and cleanup changed")
        })
        .then("Forge retries verification of the intended merged source under the same event",|w,_|{
            let effects=w.requests.lock().unwrap();
            let attempts:Vec<_>=effects.effects.iter().filter(|(op,_)|op=="verify").map(|(_,v)|v).collect();
            let initial=&w.merged.verified["requests"][0];
            let retries=&w.observations[2]["requests"];
            ensure(attempts.len()==2 && attempts[0]["action_id"]==initial["post_merge_id"] &&
                w.history["event_id"]==initial["post_merge_id"] && w.history["attempt_id"]==attempts[1]["action_id"] &&
                attempts[1]["action_id"]!=attempts[0]["action_id"] && attempts.iter().all(|r|
                    r["candidate_commit"]==initial["merge_commit"] && r["candidate_tree"]==initial["merge_tree"] &&
                    r["workflow_id"]==initial["workflow_id"] && r["correlation_id"]==w.merged.verified["correlation"]) &&
                retries.as_array().is_some_and(|r|r.len()==1) && retries[0]["status"]=="passed" &&
                retries[0]["receipt"]["action_id"]==attempts[1]["action_id"],"unrelated action, event or merged source")
        })
        .then("the main lock remains held while Forge recovers the result",|w,_|{
            let f=w.merged.fixture.as_ref().unwrap();
            let db=f.rt.block_on(f.cluster.connect("postgres")).unwrap();
            let queued:Value=f.rt.block_on(db.query_one("SELECT jsonb_build_array(status,generation) FROM forge_external_workflow.actions WHERE source_key='waiting'",&[])).unwrap().get(0);
            ensure(w.held==[true;3] && queued==json!(["queued",0]),"waiting merge acquired the lock during retry or before candidate creation")?;
            // Positive control: after the passing candidate is recorded, this same waiter must be admissible.
            let store=PgDeliveryWorkers::new(PgConfig{host:f.cluster.root.to_string_lossy().into_owned(),
                user:"forge_coding_reconciler".into(),..PgConfig::new("fixture")});
            let source=&w.merged.verified["requests"][0];
            let commit=source["merge_commit"].as_str().unwrap();
            let tree=source["merge_tree"].as_str().unwrap();
            let advanced=store.delivery_observe("homelab","fixture/homelab",commit,tree,Some(&"b".repeat(40))).map_err(|e|format!("{e:?}"))?;
            ensure(advanced["verification_id"]==source["post_merge_id"],"source observer selected an unrelated verification")?;
            let recorded=store.record_release_candidate(ObservedReleaseCandidate{project:"homelab",repository:"fixture/homelab",
                verification:source["post_merge_id"].as_str().unwrap().parse().unwrap(),commit,tree,release_baseline:None}).map_err(|e|format!("{e:?}"))?;
            ensure(recorded && f.store.create().claim("waiting-owner").unwrap().is_some_and(|l|l.kind=="merge" && l.request["fixture"]=="waiting"),
                "waiting publication was not admissible even with the passing candidate")

        });
    assert_eq!(
        verify_scenarios(FEATURE, &steps, &[TITLE])
            .unwrap()
            .scenarios,
        1
    );
}
