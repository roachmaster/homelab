//! Real PostMergeWorker decisions over shared test-only in-memory ports. No live
//! Jenkins, model, PostgreSQL or deployment receipt is exercised here.
#[path = "../../../runtime/forge-work/publication/tests/support/post_merge.rs"]
mod fixture;
use fixture::{EffectCounts, Reply, World as PostMergeWorld};
use forge_scene::bdd::{ensure, verify, Steps};
use serde_json::{json, Value};
#[derive(Default)]
struct World {
    runtime: Option<PostMergeWorld>,
    error: bool,
    first_status: Option<String>,
    frozen: Option<Value>,
}
impl World {
    fn runtime(&mut self) -> &mut PostMergeWorld {
        self.runtime.as_mut().unwrap()
    }
    fn turn(&mut self) {
        self.error = self.runtime().turn().is_err();
    }
}
fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the main verifier can retain a queued observation",
            |w: &mut World, _| {
                w.runtime = Some(PostMergeWorld::new(vec![Reply::Pending, Reply::Passed]));
                Ok(())
            },
        )
        .given(
            "the main verifier can return a success for a different tree",
            |w, _| {
                w.runtime = Some(PostMergeWorld::new(vec![Reply::WrongTree]));
                Ok(())
            },
        )
        .given("the main coordinator can reject a foreign owner", |w, _| {
            let runtime = PostMergeWorld::new(vec![]);
            runtime.state.lock().unwrap().job["owner_id"] = json!("other-owner");
            w.runtime = Some(runtime);
            Ok(())
        })
        .given(
            "the main coordinator can see an expired unsubmitted action",
            |w, _| {
                let runtime = PostMergeWorld::new(vec![]);
                runtime.state.lock().unwrap().job["deadline_expired"] = json!(true);
                w.runtime = Some(runtime);
                Ok(())
            },
        )
        .given(
            "the main verifier can retain a queued observation before expiry",
            |w, _| {
                w.runtime = Some(PostMergeWorld::new(vec![Reply::Pending, Reply::Cancelled]));
                Ok(())
            },
        )
        .given(
            "the main verifier can return an unrelated cancellation followed by exact cleanup",
            |w, _| {
                w.runtime = Some(PostMergeWorld::new(vec![
                    Reply::MissingPhases,
                    Reply::ForeignCancellation,
                    Reply::Cancelled,
                ]));
                Ok(())
            },
        )
        .when("the coordinator observes that result", |w, _| {
            w.turn();
            Ok(())
        })
        .when("the coordinator observes that action", |w, _| {
            w.turn();
            Ok(())
        })
        .when("two coordinator turns observe the same action", |w, _| {
            w.turn();
            w.first_status = Some(w.runtime().status());
            let frozen = w.runtime().state.lock().unwrap().job["request"].clone();
            w.frozen = Some(frozen);
            w.turn();
            Ok(())
        })
        .when("a later turn observes the expired deadline", |w, _| {
            w.turn();
            let frozen = w.runtime().state.lock().unwrap().job["request"].clone();
            w.frozen = Some(frozen);
            w.runtime().state.lock().unwrap().job["deadline_expired"] = json!(true);
            w.turn();
            Ok(())
        })
        .when("three coordinator turns observe the same action", |w, _| {
            w.turn();
            w.turn();
            w.first_status = Some(w.runtime().status());
            w.turn();
            Ok(())
        })
        .then(
            "the exact frozen request reaches success with one preparation",
            |w, _| {
                ensure(!w.error, "unexpected worker refusal")?;
                ensure(
                    w.first_status.as_deref() == Some("pending"),
                    "first turn was not pending",
                )?;
                let frozen = w.frozen.as_ref().unwrap();
                let runtime = w.runtime.as_ref().unwrap();
                ensure(
                    runtime.status() == "passed"
                        && runtime.counts()
                            == EffectCounts {
                                prepare: 1,
                                verify: 2,
                                cancel: 0,
                            },
                    "incorrect recovery effects",
                )?;
                let state = runtime.state.lock().unwrap();
                ensure(
                    state.checkpoints.len() == 1
                        && state
                            .effects
                            .iter()
                            .filter(|(kind, _)| kind == "verify")
                            .all(|(_, r)| r == frozen),
                    "source request changed",
                )
            },
        )
        .then(
            "the action stays pending and requires cancellation",
            |w, _| {
                ensure(!w.error, "unexpected worker refusal")?;
                let runtime = w.runtime();
                ensure(
                    runtime.status() == "pending"
                        && runtime.state.lock().unwrap().job["receipt"]["cancellation_required"]
                            == true,
                    "unbound result became proof",
                )
            },
        )
        .then("no transport, checkpoint, or finish occurs", |w, _| {
            ensure(w.error, "foreign owner was admitted")?;
            let runtime = w.runtime();
            ensure(
                runtime.counts()
                    == EffectCounts {
                        prepare: 0,
                        verify: 0,
                        cancel: 0,
                    },
                "transport was touched",
            )?;
            let state = runtime.state.lock().unwrap();
            ensure(
                state.checkpoints.is_empty() && state.finishes.is_empty(),
                "durable state changed",
            )
        })
        .then("the action fails with no transport effect", |w, _| {
            let runtime = w.runtime();
            ensure(
                runtime.status() == "failed"
                    && runtime.counts()
                        == EffectCounts {
                            prepare: 0,
                            verify: 0,
                            cancel: 0,
                        },
                "expired work started",
            )?;
            ensure(
                runtime.state.lock().unwrap().job["receipt"]["process_started"] == false,
                "missing stopped-before-submit evidence",
            )
        })
        .then(
            "cancellation finishes the action without another preparation or verification",
            |w, _| {
                let frozen = w.frozen.as_ref().unwrap();
                let runtime = w.runtime.as_ref().unwrap();
                ensure(
                    runtime.status() == "failed"
                        && runtime.counts()
                            == EffectCounts {
                                prepare: 1,
                                verify: 1,
                                cancel: 1,
                            },
                    "deadline repeated preparation or verification",
                )?;
                let state = runtime.state.lock().unwrap();
                ensure(
                    state
                        .effects
                        .iter()
                        .find(|(kind, _)| kind == "cancel")
                        .unwrap()
                        .1
                        == *frozen,
                    "cancel target changed",
                )
            },
        )
        .then(
            "only the exact cleanup finishes the retained action",
            |w, _| {
                ensure(
                    w.first_status.as_deref() == Some("pending"),
                    "foreign cancellation granted proof",
                )?;
                let runtime = w.runtime();
                ensure(
                    runtime.status() == "failed"
                        && runtime.counts()
                            == EffectCounts {
                                prepare: 1,
                                verify: 1,
                                cancel: 2,
                            },
                    "cleanup effects changed",
                )
            },
        )
}
#[test]
fn post_merge_recovery_feature() {
    let report = verify(
        include_str!("../features/post_merge_recovery.feature"),
        &steps(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(report.scenarios, 6);
}
