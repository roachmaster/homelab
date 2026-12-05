#[path = "support/post_merge.rs"]
mod fixture;
use fixture::{EffectCounts, Reply, World};
use serde_json::json;
#[test]
fn pending_polls_reuse_one_checkpointed_request() {
    let mut world = World::new(vec![Reply::Pending, Reply::Passed]);
    assert!(world.turn().unwrap());
    let frozen = world.state.lock().unwrap().job["request"].clone();
    assert_eq!(world.status(), "pending");
    assert!(world.turn().unwrap());
    assert_eq!(world.status(), "passed");
    assert_eq!(
        world.counts(),
        EffectCounts {
            prepare: 1,
            verify: 2,
            cancel: 0
        }
    );
    let state = world.state.lock().unwrap();
    assert_eq!(state.checkpoints.len(), 1);
    assert!(state
        .effects
        .iter()
        .filter(|(kind, _)| kind == "verify")
        .all(|(_, request)| request == &frozen));
    drop(state);
    assert!(!world.turn().unwrap());
    assert_eq!(
        world.counts(),
        EffectCounts {
            prepare: 1,
            verify: 2,
            cancel: 0
        }
    );
}
#[test]
fn mismatched_or_incomplete_success_remains_pending_until_exact_action_cleanup() {
    for unusable in [Reply::WrongTree, Reply::MissingPhases] {
        let mut world = World::new(vec![unusable, Reply::ForeignCancellation, Reply::Cancelled]);
        world.turn().unwrap();
        assert_eq!(world.status(), "pending");
        assert_eq!(
            world.state.lock().unwrap().job["receipt"]["cancellation_required"],
            true
        );
        world.turn().unwrap();
        assert_eq!(world.status(), "pending");
        world.turn().unwrap();
        assert_eq!(world.status(), "failed");
        assert_eq!(
            world.counts(),
            EffectCounts {
                prepare: 1,
                verify: 1,
                cancel: 2
            }
        );
        assert_eq!(world.state.lock().unwrap().checkpoints.len(), 1);
    }
}
#[test]
fn deadline_calls_cancel_with_frozen_request_without_repeated_prepare_or_verify() {
    let mut world = World::new(vec![Reply::Pending, Reply::Cancelled]);
    world.turn().unwrap();
    world.state.lock().unwrap().job["deadline_expired"] = json!(true);
    world.turn().unwrap();
    assert_eq!(world.status(), "failed");
    assert_eq!(
        world.counts(),
        EffectCounts {
            prepare: 1,
            verify: 1,
            cancel: 1
        }
    );
}
#[test]
fn denied_identity_and_lost_lease_skip_transport_checkpoint_and_finish() {
    for lease in [true, false] {
        let mut world = World::new(vec![]);
        if lease {
            world.state.lock().unwrap().job["owner_id"] = json!("foreign-owner");
        } else {
            world.state.lock().unwrap().lease = false;
        }
        assert!(world.turn().is_err());
        assert_eq!(
            world.counts(),
            EffectCounts {
                prepare: 0,
                verify: 0,
                cancel: 0
            }
        );
        let state = world.state.lock().unwrap();
        assert!(state.checkpoints.is_empty());
        assert!(state.finishes.is_empty());
    }
}
#[test]
fn expired_unsubmitted_action_fails_without_transport_and_failed_checkpoint_never_verifies() {
    let mut world = World::new(vec![]);
    world.state.lock().unwrap().job["deadline_expired"] = json!(true);
    world.turn().unwrap();
    assert_eq!(world.status(), "failed");
    assert_eq!(
        world.counts(),
        EffectCounts {
            prepare: 0,
            verify: 0,
            cancel: 0
        }
    );
    assert_eq!(
        world.state.lock().unwrap().job["receipt"]["process_started"],
        false
    );
    let mut world = World::new(vec![]);
    world.state.lock().unwrap().checkpoint_allowed = false;
    assert!(world.turn().is_err());
    assert_eq!(
        world.counts(),
        EffectCounts {
            prepare: 1,
            verify: 0,
            cancel: 0
        }
    );
    assert!(world.state.lock().unwrap().checkpoints.is_empty());
    assert_ne!(world.status(), "passed");
}
