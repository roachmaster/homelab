//! Exercise the real post-merge coordinator over the shared in-memory ports.

#[allow(dead_code)]
#[path = "../../../runtime/forge-work/publication/tests/support/post_merge.rs"]
mod fixture;

use fixture::{Reply, World as PostMergeWorld};
use forge_scene::bdd::{ensure, verify, Steps};

const FEATURE: &str = include_str!("../features/forge_pipeline_main_retry_execution.feature");

#[derive(Default)]
struct World {
    runtime: Option<PostMergeWorld>,
}

#[test]
fn stale_main_evidence_retries_the_active_event() {
    let steps = Steps::<World>::new()
        .given("the main verifier can receive an unrelated result and then confirm cleanup of the old attempt", |world, _| {
            let runtime = PostMergeWorld::new(vec![
                Reply::WrongTree,
                Reply::Cancelled,
                Reply::Passed,
            ]);
            runtime.state.lock().unwrap().job["retry_unusable_evidence"] = serde_json::json!(true);
            world.runtime = Some(runtime);
            Ok(())
        })
        .when("Forge processes the result, confirms cleanup, and takes its next coordinator turn", |world, _| {
            let runtime = world.runtime.as_mut().ok_or("main coordinator fixture missing")?;
            for _ in 0..3 {
                runtime.turn().map_err(|error| format!("{error:?}"))?;
            }
            Ok(())
        })
        .then("Forge obtains a second verification result for the intended source under the same event", |world, _| {
            let runtime = world.runtime.as_ref().ok_or("main coordinator fixture missing")?;
            let counts = runtime.counts();
            ensure(counts.cancel == 1, "the earlier attempt did not confirm cancellation")?;
            ensure(
                counts.verify == 2 && runtime.status() == "passed",
                format!("stale evidence terminated the event instead of retrying it: {counts:?}, status={}", runtime.status()),
            )?;
            let state = runtime.state.lock().map_err(|_| "fixture store lock failed")?;
            let requests: Vec<_> = state.effects.iter()
                .filter_map(|(kind, request)| (kind == "verify").then_some(request))
                .collect();
            ensure(
                requests.iter().all(|request| {
                    request["candidate_commit"] == state.job["merge_commit"]
                        && request["candidate_tree"] == state.job["merge_tree"]
                        && request["workflow_id"] == state.job["workflow_id"]
                        && request["correlation_id"] == state.job["correlation_id"]
                }),
                "a retry changed the intended source or event identity",
            )?;
            ensure(
                requests.len() == 2
                    && requests[0]["action_id"].is_string()
                    && requests[1]["action_id"].is_string()
                    && requests[0]["action_id"] != requests[1]["action_id"],
                "verification reused the cancelled provider action",
            )
        });
    let report = verify(FEATURE, &steps).unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(report.scenarios, 1);
}

#[test]
fn missing_witness_on_an_apparently_passing_main_run_recovers_the_same_event() {
    let mut runtime =
        PostMergeWorld::new(vec![Reply::MissingPhases, Reply::Cancelled, Reply::Passed]);
    runtime.state.lock().unwrap().job["retry_unusable_evidence"] = serde_json::json!(true);
    runtime.turn().unwrap();
    {
        let s = runtime.state.lock().unwrap();
        assert!(s.active);
        assert_eq!(s.finishes.len(), 1);
        assert_eq!(s.finishes[0].0, "pending");
        assert_eq!(s.finishes[0].1["retry_after_cleanup"], true);
        assert!(s.finishes[0].1["failure_summary"]
            .as_str()
            .unwrap()
            .contains("complete protected receipt"));
    }
    runtime.turn().unwrap();
    runtime.turn().unwrap();
    let s = runtime.state.lock().unwrap();
    assert!(!s.active);
    assert_eq!(
        s.finishes
            .iter()
            .map(|(status, _)| status.as_str())
            .collect::<Vec<_>>(),
        ["pending", "passed"]
    );
    let verifies: Vec<_> = s
        .effects
        .iter()
        .filter(|(effect, _)| effect == "verify")
        .map(|(_, request)| request)
        .collect();
    assert_eq!(verifies.len(), 2);
    assert_ne!(verifies[0]["action_id"], verifies[1]["action_id"]);
    for key in [
        "correlation_id",
        "workflow_id",
        "candidate_commit",
        "candidate_tree",
    ] {
        assert_eq!(verifies[0][key], verifies[1][key]);
    }
}
