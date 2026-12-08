use super::*;
use forge_ci_common::native_policy::NATIVE_PROFILE;
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
use forge_clients::fs::{FsConfig, MemoryFsClient};
use forge_clients::process::{MemoryProcessSession, SessionSpyRecorder, StreamKind};
use forge_core::bootstrap::Registry;
use forge_core::provider::Factory;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

fn wait_until_terminal(engine: &SupervisorEngine, run_number: u64) -> RunRecord {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(rec) = engine.get_by_run(run_number) {
            if rec.status.is_terminal() {
                return rec;
            }
        }
        assert!(
            Instant::now() < deadline,
            "run {run_number} did not reach terminal state in time"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn executes_fifo_verifies_fail_closed_receipts_and_records_spy_spawns() {
    let mem_fs = MemoryFsClient::new();
    let mem_proc = MemoryProcessSession::new();
    let spy_rec = SessionSpyRecorder::new();

    // Run #1: passes exit 0 cleanly with receipt cleanup_confirmed = true.
    mem_proc.push_session(
        vec![
            (
                StreamKind::Stdout,
                StreamEvent::Chunk(b"stage ok\n".to_vec()),
            ),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );
    mem_fs.seed_file(
        "/var/lib/forge-results/00000000-0000-4000-8000-000000000001.json",
        br#"{"action_id":"00000000-0000-4000-8000-000000000001","status":"passed","cleanup_confirmed":true}"#,
    );

    // Run #2: exits 0, BUT verifier receipt has cleanup_confirmed = false -> fail closed!
    mem_proc.push_session(
        vec![
            (
                StreamKind::Stdout,
                StreamEvent::Chunk(b"almost ok\n".to_vec()),
            ),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );
    mem_fs.seed_file(
        "/var/lib/forge-results/00000000-0000-4000-8000-000000000002.json",
        br#"{"action_id":"00000000-0000-4000-8000-000000000002","status":"passed","cleanup_confirmed":false}"#,
    );

    // Run #3: exits 0, BUT receipt is missing -> fail closed (`receipt_missing`)!
    mem_proc.push_session(
        vec![
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );

    // Run #4: exits 0, BUT receipt action_id does not match -> fail closed (`receipt_action_mismatch`)!
    mem_proc.push_session(
        vec![
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );
    mem_fs.seed_file(
        "/var/lib/forge-results/00000000-0000-4000-8000-000000000004.json",
        br#"{"action_id":"00000000-0000-4000-8000-000000000999","status":"passed","cleanup_confirmed":true}"#,
    );

    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Memory(mem_fs))
        .with_process_session(CoreMode::spy_memory(mem_proc, spy_rec.clone()));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), facade_factory) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    let mut cfg = ServiceConfig::default_for_state_dir(
        "/var/lib/forge-ci-service",
        "token-secret-0123456789",
    );
    cfg.results_root = PathBuf::from("/var/lib/forge-results");

    let engine = SupervisorEngine::start(cfg, facade).unwrap();
    let (r1, _) = engine
        .submit(
            "00000000-0000-4000-8000-000000000001".into(),
            "branch/feature-agy".into(),
            NATIVE_PROFILE.into(),
            None,
        )
        .unwrap();
    let (r2, _) = engine
        .submit(
            "00000000-0000-4000-8000-000000000002".into(),
            "main".into(),
            NATIVE_PROFILE.into(),
            None,
        )
        .unwrap();
    let (r3, _) = engine
        .submit(
            "00000000-0000-4000-8000-000000000003".into(),
            "main".into(),
            NATIVE_PROFILE.into(),
            None,
        )
        .unwrap();
    let (r4, _) = engine
        .submit(
            "00000000-0000-4000-8000-000000000004".into(),
            "main".into(),
            NATIVE_PROFILE.into(),
            None,
        )
        .unwrap();

    let done1 = wait_until_terminal(&engine, r1.run_number);
    let done2 = wait_until_terminal(&engine, r2.run_number);
    let done3 = wait_until_terminal(&engine, r3.run_number);
    let done4 = wait_until_terminal(&engine, r4.run_number);

    assert_eq!(done1.status, RunStatus::Passed);
    assert_eq!(done1.verdict, Verdict::Passed);
    assert!(done1.cleanup_confirmed);
    assert_eq!(engine.read_output(1).unwrap(), "stage ok\n");

    assert_eq!(done2.status, RunStatus::Failed);
    assert_eq!(done2.verdict, Verdict::Failed);
    assert!(!done2.cleanup_confirmed);
    assert_eq!(
        done2.failure_reason.as_deref(),
        Some("receipt_cleanup_unconfirmed")
    );

    assert_eq!(done3.status, RunStatus::Failed);
    assert_eq!(done3.verdict, Verdict::Failed);
    assert!(!done3.cleanup_confirmed);
    assert_eq!(done3.failure_reason.as_deref(), Some("receipt_missing"));

    assert_eq!(done4.status, RunStatus::Failed);
    assert_eq!(done4.verdict, Verdict::Failed);
    assert!(!done4.cleanup_confirmed);
    assert_eq!(
        done4.failure_reason.as_deref(),
        Some("receipt_action_mismatch")
    );

    let entries = spy_rec.entries();
    assert_eq!(entries.len(), 4);
    assert_eq!(
        entries[0].request.argv,
        vec![
            "/usr/local/libexec/forge-native-ci-check",
            "00000000-0000-4000-8000-000000000001"
        ]
    );
    match &entries[0].request.env {
        forge_clients::process::EnvPolicy::Cleared { set, .. } => {
            assert_eq!(set.get("BUILD_NUMBER").map(String::as_str), Some("1"));
            assert_eq!(set.get("FORGE_RUN_NUMBER").map(String::as_str), Some("1"));
            assert_eq!(
                set.get("JOB_NAME").map(String::as_str),
                Some("forge-native-candidate")
            );
        }
        other => panic!("unexpected env policy: {other:?}"),
    }
    assert_eq!(
        entries[1].request.argv,
        vec![
            "/usr/local/libexec/forge-native-ci-check",
            "00000000-0000-4000-8000-000000000002"
        ]
    );
    engine.stop();
}

#[test]
fn real_subprocess_timeout_is_reaped_and_marked_failed() {
    let base = std::env::temp_dir()
        .canonicalize()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(format!("forge-ci-svc-sup-{}", uuid::Uuid::new_v4()));
    let state_dir = base.join("state");
    fs::create_dir_all(&state_dir).unwrap();
    let script = base.join("slow-check.sh");
    fs::write(&script, "#!/bin/sh\necho starting\nsleep 30\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Production(FsConfig::default()))
        .with_process_session(CoreMode::production(
            forge_clients::process::ProcessSessionConfig,
        ));
    let frozen = Registry::new()
        .register(register_clients(facade_cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), facade_factory) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    let mut cfg = ServiceConfig::default_for_state_dir(&state_dir, "token-secret-0123456789");
    cfg.check_command = vec![script.to_string_lossy().into_owned()];
    cfg.timeout_seconds = 1;
    cfg.shutdown_grace_seconds = 1;

    let engine = SupervisorEngine::start(cfg, facade).unwrap();
    let (r1, _) = engine
        .submit(
            "00000000-0000-4000-8000-000000000099".into(),
            "detached".into(),
            NATIVE_PROFILE.into(),
            None,
        )
        .unwrap();
    let done = wait_until_terminal(&engine, r1.run_number);
    assert_eq!(done.status, RunStatus::TimedOut);
    assert_eq!(done.verdict, Verdict::Failed);
    assert!(done.cleanup_confirmed);
    assert_eq!(done.failure_reason.as_deref(), Some("verifier_timeout"));
    assert!(engine.read_output(1).unwrap().contains("starting"));
    engine.stop();
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn installed_peer_pin_rejects_a_single_root_submission_and_a_mixed_receipt() {
    use forge_ci_common::native_policy::{
        native_manifest_sha256, native_manifest_sha256_for_policy, peer_policy_sha256,
    };
    let mem = MemoryFsClient::new();
    let sessions = MemoryProcessSession::new();
    let mut cfg = ServiceConfig::default_for_state_dir(
        "/var/lib/forge-ci-service",
        "token-secret-0123456789",
    );
    cfg.policy_sha256 = peer_policy_sha256();
    let mut ids = Vec::new();
    for index in 1..=2 {
        let id = format!("00000000-0000-4000-8000-{index:012}");
        sessions.push_session(vec![], forge_clients::process::ExitStatus::Exited(0));
        let mut result =
            serde_json::json!({"action_id":id,"status":"passed","cleanup_confirmed":true});
        if index == 1 {
            result["policy_sha256"] = serde_json::json!(cfg.policy_sha256);
        }
        mem.seed_file(
            cfg.results_root.join(format!("{id}.json")),
            serde_json::to_vec(&result).unwrap(),
        );
        ids.push(id);
    }
    let expected = native_manifest_sha256_for_policy("main", &cfg.policy_sha256).unwrap();
    let facade_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::Memory(mem))
        .with_process_session(CoreMode::Memory(sessions));
    let ((), factory) = Registry::new()
        .register(register_clients(facade_cfg).unwrap())
        .unwrap()
        .freeze()
        .unwrap()
        .into_factories();
    let engine = SupervisorEngine::start(cfg, factory.create().unwrap()).unwrap();
    assert!(engine
        .submit(
            ids[0].clone(),
            "main".into(),
            NATIVE_PROFILE.into(),
            Some(native_manifest_sha256("main").unwrap())
        )
        .is_err());
    let (first, _) = engine
        .submit(
            ids[0].clone(),
            "main".into(),
            NATIVE_PROFILE.into(),
            Some(expected.clone()),
        )
        .unwrap();
    assert_eq!(first.gate_manifest_sha256, expected);
    assert_eq!(first.policy_sha256, peer_policy_sha256());
    assert_eq!(
        wait_until_terminal(&engine, first.run_number).status,
        RunStatus::Passed
    );
    let (second, _) = engine
        .submit(ids[1].clone(), "main".into(), NATIVE_PROFILE.into(), None)
        .unwrap();
    assert_eq!(
        wait_until_terminal(&engine, second.run_number)
            .failure_reason
            .as_deref(),
        Some("receipt_policy_mismatch")
    );
    engine.stop();
}
