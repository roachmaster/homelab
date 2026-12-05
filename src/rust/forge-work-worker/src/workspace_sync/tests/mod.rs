//! Unit proofs of durable workspace transitions.

use super::*;

fn id(value: u128) -> Uuid {
    Uuid::from_u128(value)
}

fn ledger() -> WorkspaceLedger {
    WorkspaceLedger::new(Assignment {
        scope: SyncScope {
            owner: "owner".into(),
            project: "homelab".into(),
            agent: "grok".into(),
        },
        namespace: "cicd".into(),
        claim: "grok-workspace".into(),
        branch: "feature/grok".into(),
    })
    .unwrap()
}

fn target(sequence: u64, revision: &str) -> Target {
    Target {
        sequence,
        revision: revision.repeat(40),
    }
}

fn acquire(ledger: &mut WorkspaceLedger, holder: Uuid, lease: Uuid) -> SyncAttempt {
    let Acquire::Granted(attempt) = ledger.acquire_sync(holder, lease) else {
        panic!("expected sync writer");
    };
    attempt
}

fn conflict(attempt: &SyncAttempt) -> SyncResult {
    SyncResult::Conflict(Conflict {
        feature_revision: "f".repeat(40),
        main_revision: attempt.main_revision.clone(),
        paths: vec!["src/lib.rs".into()],
    })
}

#[test]
fn one_writer_from_feature_checkpoint_through_repair_and_replay() {
    let mut ledger = ledger();
    assert!(ledger.acquire_feature(id(1)));
    assert!(ledger.desire(target(1, "a")).unwrap());
    assert_eq!(ledger.acquire_sync(id(2), id(3)), Acquire::Busy);
    assert!(!ledger.release_feature(id(4)));
    assert!(ledger.release_feature(id(1)));
    let attempt = acquire(&mut ledger, id(2), id(3));
    assert_eq!(ledger.acquire_sync(id(4), id(6)), Acquire::Busy);
    assert_eq!(acquire(&mut ledger, id(2), id(7)), attempt);
    let repair = Settlement::RepairQueued { task_id: id(3) };
    let result = conflict(&attempt);
    assert_eq!(
        ledger.settle_sync(id(4), attempt.clone(), result.clone()),
        Ok(Settlement::Superseded)
    );
    assert_eq!(
        ledger.settle_sync(id(2), attempt.clone(), result.clone()),
        Ok(repair.clone())
    );
    assert_eq!(
        ledger.settle_sync(id(2), attempt.clone(), result),
        Ok(repair)
    );
    assert!(ledger
        .settle_sync(id(2), attempt, SyncResult::Synced)
        .is_err());
    let repair = ledger.acquire_repair(id(5), id(8)).unwrap();
    assert_eq!(repair.lease, id(8));
    assert_eq!(repair.assignment, *ledger.assignment());
    assert!(ledger.acquire_repair(id(4), id(9)).is_none());
    assert_eq!(ledger.acquire_repair(id(5), id(9)), Some(repair.clone()));
    assert!(!ledger.acquire_feature(id(1)));
    assert!(!ledger.finish_repair(id(4), &repair, &"a".repeat(40)));
    assert!(ledger.finish_repair(id(5), &repair, &"a".repeat(40)));
    assert!(ledger.acquire_repair(id(5), id(9)).is_none());
    assert!(ledger.acquire_feature(id(1)));
}

#[test]
fn newer_target_retains_unsettled_writer_and_fences_old_results() {
    let mut ledger = ledger();
    ledger.desire(target(1, "a")).unwrap();
    let attempt = acquire(&mut ledger, id(1), id(2));
    ledger
        .settle_sync(id(1), attempt.clone(), conflict(&attempt))
        .unwrap();
    let repair = ledger.acquire_repair(id(1), id(3)).unwrap();
    ledger.desire(target(2, "b")).unwrap();
    assert_eq!(ledger.acquire_repair(id(1), id(4)), Some(repair.clone()));
    assert_eq!(ledger.acquire_sync(id(4), id(5)), Acquire::Busy);
    assert!(!ledger.finish_repair(id(1), &repair, &"b".repeat(40)));
    assert_eq!(ledger.acquire_sync(id(4), id(5)), Acquire::Busy);
    assert!(!ledger.finish_repair(id(1), &repair, &"a".repeat(40)));
    assert!(!ledger.desire(target(1, "a")).unwrap());
    assert!(ledger.desire(target(2, "a")).is_err());
    assert_eq!(
        acquire(&mut ledger, id(4), id(5)).main_revision,
        "b".repeat(40)
    );
}

#[test]
fn retries_exhaust_once_without_queueing_repairs() {
    let mut ledger = ledger();
    ledger.desire(target(1, "a")).unwrap();
    for value in 1..=3 {
        let attempt = acquire(&mut ledger, id(10), id(value));
        let result = SyncResult::Retry {
            reason: "fetch failed".into(),
        };
        let expected = if value < 3 {
            Settlement::RetryScheduled
        } else {
            Settlement::RetryExhausted
        };
        assert_eq!(
            ledger.settle_sync(id(10), attempt.clone(), result.clone()),
            Ok(expected.clone())
        );
        assert_eq!(ledger.settle_sync(id(10), attempt, result), Ok(expected));
        assert!(ledger.acquire_repair(id(10), id(4)).is_none());
    }
    assert_eq!(ledger.acquire_sync(id(10), id(4)), Acquire::RetryExhausted);
    assert!(!ledger.desire(target(1, "a")).unwrap());
    assert_eq!(ledger.acquire_sync(id(10), id(4)), Acquire::RetryExhausted);
    ledger.desire(target(2, "b")).unwrap();
    assert_eq!(
        acquire(&mut ledger, id(10), id(4)).main_revision,
        "b".repeat(40)
    );
}

#[test]
fn a_new_merge_cannot_discard_an_unfinished_rebase_before_repair_claim() {
    for before_settlement in [true, false] {
        let mut ledger = ledger();
        ledger.desire(target(1, "a")).unwrap();
        let attempt = acquire(&mut ledger, id(1), id(2));
        if before_settlement {
            ledger.desire(target(2, "b")).unwrap();
        }
        let conflict = conflict(&attempt);
        let result = ledger
            .settle_sync(id(1), attempt.clone(), conflict.clone())
            .unwrap();
        assert_eq!(
            result,
            Settlement::RepairQueued {
                task_id: attempt.lease
            }
        );
        if !before_settlement {
            // Resume an existing pre-upgrade JSON row. It has no repair_target.
            let mut saved = serde_json::to_value(&ledger).unwrap();
            saved.as_object_mut().unwrap().remove("repair_target");
            ledger = serde_json::from_value(saved).unwrap();
            ledger.desire(target(2, "b")).unwrap();
        }
        let mut restored: WorkspaceLedger =
            serde_json::from_value(serde_json::to_value(ledger).unwrap()).unwrap();
        assert_eq!(
            restored.settle_sync(id(1), attempt.clone(), conflict),
            Ok(result)
        );
        assert!(!restored.acquire_feature(id(5)));
        assert_eq!(restored.acquire_sync(id(6), id(7)), Acquire::Busy);
        let repair = restored.acquire_repair(id(1), id(8)).unwrap();
        assert_eq!(repair.repair.task_id, attempt.lease);
        assert_eq!(repair.repair.conflict.main_revision, "a".repeat(40));
        assert!(!restored.finish_repair(id(1), &repair, &"a".repeat(40)));
        assert_eq!(
            acquire(&mut restored, id(1), id(9)).main_revision,
            "b".repeat(40)
        );
    }
}

#[test]
fn stopped_repairs_retry_once_then_require_the_original_checkpoint() {
    use super::super::{RepairDisposition, RepairStop};
    let mut state = ledger();
    state.desire(target(1, "a")).unwrap();
    let a = acquire(&mut state, id(1), id(2));
    state.settle_sync(id(1), a.clone(), conflict(&a)).unwrap();
    let first = state.acquire_repair(id(1), id(3)).unwrap();
    let failure = |s: &str| RepairStop::Failure(s.into());
    assert_eq!(
        state.stop_repair(id(2), &first, failure("wrong writer")),
        Ok(RepairDisposition::Superseded)
    );
    assert!(state.stop_repair(id(1), &first, failure(" ")).is_err());
    assert_eq!(
        state.stop_repair(id(1), &first, failure("initial")),
        Ok(RepairDisposition::RetryScheduled)
    );
    assert_eq!(
        state.stop_repair(id(1), &first, failure("late")),
        Ok(RepairDisposition::Superseded)
    );
    let retry = state.acquire_repair(id(1), id(4)).unwrap();
    assert_eq!(retry.repair.task_id, first.repair.task_id);
    assert_eq!(retry.repair.stage.job_action(), Some("continue"));
    assert!(state
        .stop_repair(id(1), &retry, RepairStop::Restored("f".repeat(40)))
        .is_err());
    assert_eq!(
        state.stop_repair(id(1), &retry, failure("second")),
        Ok(RepairDisposition::AbortScheduled)
    );
    let mut recovered: WorkspaceLedger =
        serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    let abort = recovered.acquire_repair(id(1), id(5)).unwrap();
    assert_eq!(abort.repair.stage.job_action(), Some("abort"));
    assert!(!recovered.finish_repair(id(1), &abort, &"a".repeat(40)));
    assert!(recovered
        .stop_repair(id(1), &abort, RepairStop::Restored("e".repeat(40)))
        .is_err());
    assert_eq!(
        recovered.acquire_repair(id(1), id(6)).as_ref(),
        Some(&abort)
    );
    assert_eq!(
        recovered.stop_repair(id(1), &abort, RepairStop::Restored("f".repeat(40))),
        Ok(RepairDisposition::TerminalFailure)
    );
    assert!(
        matches!(&recovered.repair.as_ref().unwrap().stage, RepairStage::Failed{first_error,retry_error,restored}
        if first_error=="initial" && retry_error=="second" && restored==&"f".repeat(40))
    );
    recovered.desire(target(2, "b")).unwrap();
    assert_eq!(recovered.acquire_repair(id(1), id(7)), None);
    assert_eq!(
        recovered.acquire_sync(id(1), id(8)),
        Acquire::RetryExhausted
    );
    assert!(!recovered.acquire_feature(id(9)));
}

#[test]
fn an_oom_before_conflict_evidence_keeps_its_target_across_new_main_and_restart() {
    let mut state = ledger();
    state.desire(target(1, "a")).unwrap();
    let old = acquire(&mut state, id(1), id(2));
    state.desire(target(2, "b")).unwrap();
    for _ in 0..2 {
        assert_eq!(
            state.settle_sync(id(1), old.clone(), SyncResult::WriterOom),
            Ok(Settlement::RetryScheduled)
        );
    }
    let stored = serde_json::to_value(state).unwrap();
    assert_eq!(
        stored["last_sync"]["result"]["Retry"]["reason"],
        "bound workspace writer was OOMKilled"
    );
    let mut recovered: WorkspaceLedger = serde_json::from_value(stored).unwrap();
    let retry = acquire(&mut recovered, id(1), id(3));
    assert_eq!(retry.main_revision, old.main_revision);
    assert_eq!(
        recovered.settle_sync(id(1), retry.clone(), conflict(&retry)),
        Ok(Settlement::RepairQueued { task_id: id(3) })
    );
    let owner = recovered.acquire_repair(id(1), id(4)).unwrap();
    assert_eq!(owner.repair.task_id, id(3));
    assert!(
        !recovered.finish_repair(id(1), &owner, &old.main_revision),
        "the newer main still requires synchronization"
    );
    assert!(recovered.acquire_repair(id(1), id(6)).is_none());
    assert_eq!(
        acquire(&mut recovered, id(1), id(5)).main_revision,
        "b".repeat(40)
    );
}

#[test]
fn an_oom_during_restoration_retries_only_the_abort_and_never_claims_a_clean_checkout() {
    use super::super::{RepairDisposition, RepairStop};
    let mut ledger = ledger();
    ledger.desire(target(1, "a")).unwrap();
    let attempt = acquire(&mut ledger, id(1), id(2));
    ledger
        .settle_sync(id(1), attempt.clone(), conflict(&attempt))
        .unwrap();
    for (next, disposition) in [
        (3, RepairDisposition::RetryScheduled),
        (4, RepairDisposition::AbortScheduled),
    ] {
        let held = ledger.acquire_repair(id(1), id(next)).unwrap();
        assert!(ledger
            .stop_repair(id(1), &held, RepairStop::AbortOom)
            .is_err());
        assert_eq!(
            ledger.stop_repair(id(1), &held, RepairStop::Failure("conflict".into())),
            Ok(disposition)
        );
    }
    for index in 0..MAX_FAILURES {
        let held = ledger
            .acquire_repair(id(1), id(10 + u128::from(index)))
            .unwrap();
        assert_eq!(held.repair.stage.job_action(), Some("abort"));
        assert_eq!(
            ledger.stop_repair(id(9), &held, RepairStop::AbortOom),
            Ok(RepairDisposition::Superseded)
        );
        let outcome = ledger
            .stop_repair(id(1), &held, RepairStop::AbortOom)
            .unwrap();
        let expected = if index + 1 == MAX_FAILURES {
            RepairDisposition::RestorationExhausted
        } else {
            RepairDisposition::AbortScheduled
        };
        assert_eq!(outcome, expected);
        assert_eq!(
            ledger.stop_repair(id(1), &held, RepairStop::AbortOom),
            Ok(RepairDisposition::Superseded)
        );
        ledger = serde_json::from_value(serde_json::to_value(&ledger).unwrap()).unwrap();
    }
    ledger.desire(target(2, "b")).unwrap();
    assert!(ledger.acquire_repair(id(1), id(20)).is_none());
    assert!(!ledger.acquire_feature(id(22)));
    assert_eq!(ledger.acquire_sync(id(1), id(24)), Acquire::RetryExhausted);
    assert!(matches!(
        ledger.repair.as_ref().unwrap().stage,
        RepairStage::Aborting { .. }
    ));
}
