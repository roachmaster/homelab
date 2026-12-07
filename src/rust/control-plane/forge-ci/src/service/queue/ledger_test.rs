use super::*;
use forge_ci_common::native_policy::NATIVE_PROFILE;
use forge_clients::fs::{FsService, MemoryFsClient};

fn req(id: &str, scope: &str, ts: u64) -> EnqueueRequest {
    EnqueueRequest {
        action_id: id.to_string(),
        branch_scope: scope.to_string(),
        verification_profile: NATIVE_PROFILE.to_string(),
        supplied_manifest_sha256: None,
        now_ms: ts,
    }
}

#[test]
fn fifo_queue_and_monotonic_run_numbers_survive_restart_without_reuse() {
    let fs = FsService::from_io(MemoryFsClient::new());
    let state_dir = PathBuf::from("/var/lib/forge-ci-service");
    let mut ledger = DurableLedger::load_or_init(&fs, &state_dir).unwrap();

    let (r1, created1) = ledger
        .enqueue(&fs, req("00000000-0000-4000-8000-000000000001", "main", 10))
        .unwrap();
    let (r2, created2) = ledger
        .enqueue(
            &fs,
            req(
                "00000000-0000-4000-8000-000000000002",
                "branch/feature-agy",
                20,
            ),
        )
        .unwrap();
    let (r3, created3) = ledger
        .enqueue(
            &fs,
            req("00000000-0000-4000-8000-000000000003", "detached", 30),
        )
        .unwrap();
    assert!(created1 && created2 && created3);
    assert_eq!((r1.run_number, r2.run_number, r3.run_number), (1, 2, 3));
    assert_eq!(ledger.next_run_number(), 4);

    // Idempotent duplicate returns existing run without burning a number; conflict rejects.
    let (dup, dup_created) = ledger
        .enqueue(&fs, req("00000000-0000-4000-8000-000000000001", "main", 40))
        .unwrap();
    assert!(!dup_created);
    assert_eq!(dup.run_number, 1);
    assert!(matches!(
        ledger.enqueue(
            &fs,
            req("00000000-0000-4000-8000-000000000001", "detached", 50)
        ),
        Err(LedgerError::Conflict(_))
    ));

    // Dequeue run #1 (now Running mid-flight), leave #2 and #3 queued, then simulate restart.
    let active = ledger.dequeue_next(&fs, 100).unwrap().unwrap();
    assert_eq!(active.run_number, 1);
    drop(ledger);

    let mut reloaded = DurableLedger::load_or_init(&fs, &state_dir).unwrap();
    assert_eq!(reloaded.next_run_number(), 4);
    assert_eq!(reloaded.queue_len(), 2);

    let after_crash_1 = reloaded.get_by_run(1).unwrap();
    assert_eq!(after_crash_1.status, RunStatus::Interrupted);
    assert_eq!(after_crash_1.verdict, Verdict::Failed);
    assert!(!after_crash_1.cleanup_confirmed);

    let next_fifo = reloaded.dequeue_next(&fs, 200).unwrap().unwrap();
    assert_eq!(next_fifo.run_number, 2);
    let next_fifo_2 = reloaded.dequeue_next(&fs, 210).unwrap().unwrap();
    assert_eq!(next_fifo_2.run_number, 3);
    assert!(reloaded.dequeue_next(&fs, 220).unwrap().is_none());

    let (r4, _) = reloaded
        .enqueue(
            &fs,
            req("00000000-0000-4000-8000-000000000004", "main", 300),
        )
        .unwrap();
    assert_eq!(r4.run_number, 4);
}

#[test]
fn compares_verdicts_in_shadow_mode_and_filters_history() {
    let fs = FsService::from_io(MemoryFsClient::new());
    let state_dir = PathBuf::from("/var/lib/forge-ci-service");
    let mut ledger = DurableLedger::load_or_init(&fs, &state_dir).unwrap();
    let (r1, _) = ledger
        .enqueue(
            &fs,
            req(
                "00000000-0000-4000-8000-000000000010",
                "branch/feature-agy",
                100,
            ),
        )
        .unwrap();
    ledger.dequeue_next(&fs, 110).unwrap();
    ledger
        .mark_finished(
            &fs,
            r1.run_number,
            RunCompletion {
                status: RunStatus::Passed,
                verdict: Verdict::Passed,
                cleanup_confirmed: true,
                exit_code: Some(0),
                failure_reason: None,
                output_sha256: Some("a".repeat(64)),
                output_bytes: 12,
                output_truncated: false,
                log_file: Some("runs/run-1.log".into()),
                finished_at_ms: 120,
            },
        )
        .unwrap();

    let matched = ledger
        .record_shadow_comparison(
            &fs,
            1,
            &JenkinsShadowVerdict {
                build_number: Some(42),
                result: "SUCCESS".into(),
                cleanup_confirmed: true,
                branch_scope: Some("branch/feature-agy".into()),
            },
        )
        .unwrap();
    assert_eq!(
        matched.shadow,
        ShadowComparison::Matched {
            jenkins_build: Some(42)
        }
    );

    let diverged = compare_with_jenkins(
        &matched,
        &JenkinsShadowVerdict {
            build_number: Some(43),
            result: "FAILURE".into(),
            cleanup_confirmed: true,
            branch_scope: Some("branch/feature-agy".into()),
        },
    );
    assert!(matches!(diverged, ShadowComparison::Diverged { .. }));
    assert_eq!(
        ledger
            .history(10, Some("branch/feature-agy"), Some(RunStatus::Passed))
            .len(),
        1
    );
}
