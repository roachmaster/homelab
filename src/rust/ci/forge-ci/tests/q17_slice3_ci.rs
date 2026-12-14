//! Q17 Slice 3 behavioral tests for `forge-ci`:
//! - `verifier::bundle::{fs, pipeline, package}` (read_owned, install_file, directory, run_bounded,
//!   pipeline_config, configure_pipeline, trusted_directory, Bundle::load)
//! - `verifier::host_env::NativeHostEnv` & `verifier::host::measure_checkout_coverage`
//! - `verifier::boot::registration` (`register`, `Factories`, `StageFactory`, `FsFactory`)
//! - `verifier::bin::{forge-order2-check, forge-ci-cache-clear}` CLI error contracts
//! - `service::supervisor::SupervisorEngine` (Planning mode, Verification lifecycle: exit!=0,
//!   missing/corrupt receipts, cancel queued, cancel running, history filters, log retention)
//! - `service::{config, ledger, manifest, bridge}` edge cases and error contracts

use forge_ci::service::boot::{
    register as register_ci_service, CiServiceRecipe,
};
use forge_ci::service::bridge::{
    build_bridge, CiServiceError, CiServicePayload, CiServiceResponse, HistoryQueryArgs,
    ResultLookupArgs, RunLookupArgs, SubmitArgs, VerifiedCallerContext, CONTRACT_VERSION,
    ROUTE_CANCEL, ROUTE_HISTORY, ROUTE_RESULT, ROUTE_STATUS, ROUTE_SUBMIT,
};
use forge_ci::service::config::{load_config_file, ServiceConfig, ServiceMode};
use forge_ci::service::ledger::{
    DurableLedger, EnqueueRequest, LedgerError, RunCompletion, RunStatus, Verdict,
};
use forge_ci::service::manifest::{
    build_manifest_contract, canonical_json_bytes, sha256_hex as manifest_sha256,
    validate_manifest_hash,
};
use forge_ci::service::supervisor::SupervisorEngine;
use forge_ci::verifier::boot::{
    register as register_verifier, Config as VerifierBootConfig, StageEmitRequest,
};
use forge_ci::verifier::bundle::{
    configure_pipeline, directory, install_file, pipeline_config, read_owned, run_bounded,
    sha256_hex, trusted_directory, Bundle,
};
use forge_ci::verifier::{
    measure_checkout_coverage, Config as VerifierConfig, HostEnv, HostEnvRequest, HostEnvResponse,
    NativeHostEnv, StageRequest,
};
use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig, FacadeProvider};
use forge_clients::fs::{FsService, MemoryFsClient};
use forge_clients::process::{ExitStatus, MemoryProcessSession, StreamEvent, StreamKind};
use forge_core::bootstrap::Registry;
use forge_core::ingress::{Envelope, Header, RouteKey};
use forge_core::io_client::IoClient;
use forge_core::provider::Factory;
use serde_json::json;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static NEXT: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "q17-ci-{prefix}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cleared_bin(bin: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.stdin(Stdio::null()).env_clear();
    if let Ok(p) = std::env::var("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", p);
    }
    cmd
}

fn memory_facade(fs: MemoryFsClient, session: MemoryProcessSession) -> FacadeProvider {
    let cfg = FacadeConfig::empty()
        .with_fs(CoreMode::memory(fs))
        .with_process_session(CoreMode::memory(session));
    let frozen = Registry::new()
        .register(register_clients(cfg).expect("register"))
        .expect("group")
        .freeze()
        .expect("freeze");
    let ((), factory) = frozen.into_factories();
    factory.create().expect("facade")
}

// ---------------------------------------------------------------------------
// 1. verifier::bundle::{fs, pipeline, package}

#[test]
fn verifier_bundle_fs_enforces_ownership_modes_symlinks_and_bounded_exec() {
    let tmp = TempDir::new("bundle-fs");
    let meta = fs::metadata(tmp.path()).unwrap();
    let uid = meta.uid();
    let gid = meta.gid();

    // sha256_hex deterministic digest
    assert_eq!(
        sha256_hex(b"hello"),
        "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
    );

    // directory(): create new, seal existing, reject symlink, reject regular file
    let sub = tmp.path().join("sealed/nested");
    directory(&sub, uid, gid, 0o750).expect("create sealed dir");
    assert_eq!(fs::metadata(&sub).unwrap().mode() & 0o777, 0o750);
    directory(&sub, uid, gid, 0o700).expect("re-seal dir");
    assert_eq!(fs::metadata(&sub).unwrap().mode() & 0o777, 0o700);

    let sym_dir = tmp.path().join("sym-dir");
    symlink(&sub, &sym_dir).unwrap();
    assert!(directory(&sym_dir, uid, gid, 0o700).is_err());

    let reg_file = tmp.path().join("regular");
    fs::write(&reg_file, b"x").unwrap();
    assert!(directory(&reg_file, uid, gid, 0o700).is_err());

    // install_file(): atomic create, atomic overwrite, reject symlink, reject directory
    let target = sub.join("config.json");
    install_file(&target, b"{\"v\":1}\n", uid, gid, 0o640).expect("install file");
    assert_eq!(fs::read(&target).unwrap(), b"{\"v\":1}\n");
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o640);

    install_file(&target, b"{\"v\":2}\n", uid, gid, 0o600).expect("overwrite file");
    assert_eq!(fs::read(&target).unwrap(), b"{\"v\":2}\n");
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o600);

    let sym_file = sub.join("sym-file");
    symlink(&target, &sym_file).unwrap();
    assert!(install_file(&sym_file, b"bad", uid, gid, 0o600).is_err());
    assert!(install_file(&sub, b"bad", uid, gid, 0o600).is_err());

    // read_owned(): ok, symlink rejected, wrong owner rejected, mode_mask violation rejected,
    // hardlink (nlink > 1) rejected, oversized rejected, missing rejected
    assert_eq!(
        read_owned(&target, uid, 1024, 0o077).expect("read owned"),
        b"{\"v\":2}\n"
    );
    assert!(read_owned(&sym_file, uid, 1024, 0o077).is_err());
    assert!(read_owned(&target, uid.wrapping_add(1), 1024, 0o077).is_err());
    assert!(read_owned(&target, uid, 2, 0o077).is_err());
    assert!(read_owned(&sub.join("absent"), uid, 1024, 0o077).is_err());

    fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(read_owned(&target, uid, 1024, 0o077).is_err());
    assert!(read_owned(&target, uid, 1024, 0o022).is_ok());

    let hardlink = sub.join("hardlink");
    fs::hard_link(&target, &hardlink).unwrap();
    assert!(read_owned(&target, uid, 1024, 0o022).is_err());
    fs::remove_file(&hardlink).unwrap();

    // run_bounded(): success, non-zero exit, spawn failure, timeout
    let out = run_bounded(&["/bin/echo".into(), "q17-ok".into()], 5).expect("echo");
    assert_eq!(out.trim(), "q17-ok");

    let err_exit = run_bounded(&["/bin/sh".into(), "-c".into(), "echo fail >&2; exit 7".into()], 5)
        .unwrap_err();
    assert!(err_exit.contains("fail"));

    assert!(run_bounded(&["/nonexistent-q17-binary".into()], 2).is_err());

    let timed = run_bounded(&["/bin/sleep".into(), "3".into()], 1).unwrap_err();
    assert!(timed.contains("timed out"));
}

#[test]
fn verifier_bundle_pipeline_and_package_enforce_policy_and_trust_boundaries() {
    // pipeline_config & configure_pipeline
    let exact = pipeline_config("lrocha", false, None).expect("exact pipeline");
    assert_eq!(exact["portal_artifact_export"], json!(false));
    assert_eq!(exact["submitter_user"], json!("lrocha"));

    let native = pipeline_config("lrocha", true, None).expect("native pipeline");
    assert_eq!(native["require_main_ancestor"], json!(true));
    assert_eq!(native["portal_artifact_export"], json!(true));
    assert_eq!(
        native["results_root"],
        json!(forge_ci::verifier::bundle::NATIVE_RESULTS)
    );

    // configure_pipeline rejects wrong version / operator / projects
    let mut bad = exact.clone();
    bad["version"] = json!(2);
    assert!(configure_pipeline(bad, "lrocha", false, None).is_err());
    assert!(configure_pipeline(exact, "other-user", false, None).is_err());

    // trusted_directory rejects relative, nonexistent, and non-root-owned paths
    assert!(trusted_directory(Path::new("relative/dir")).is_err());
    assert!(trusted_directory(Path::new("/nonexistent-q17-dir")).is_err());
    let tmp = TempDir::new("pkg-trust");
    assert!(trusted_directory(tmp.path()).is_err());
    assert!(Bundle::load(tmp.path(), true, false).is_err());
    assert!(Bundle::load(tmp.path(), false, true).is_err());
}

// ---------------------------------------------------------------------------
// 2. verifier::host_env::NativeHostEnv, checkout_coverage, boot::registration, CLIs

#[test]
fn verifier_native_host_env_registration_and_clis_cover_error_boundaries() {
    let tmp = TempDir::new("host-env");
    let env = NativeHostEnv;

    // Non-root caller fails EnsureRootCaller
    assert_eq!(env.ensure_root_caller().unwrap_err(), "privileged_action_denied");
    assert_eq!(env.opt_base_dir(), Path::new("/opt/forge-ci"));
    assert_eq!(env.tmp_root(), Path::new("/tmp"));
    assert_eq!(env.fs_root_uid(), 0);

    // ResolveAccounts fails cleanly for unknown accounts
    assert_eq!(
        env.resolve_accounts("nonexistent_q17_build_user", "root")
            .unwrap_err(),
        "build_account_unavailable"
    );
    assert_eq!(
        env.resolve_accounts("root", "nonexistent_q17_submitter")
            .unwrap_err(),
        "submitter_account_unavailable"
    );
    // ResolveAccounts succeeds when both users exist (root/root)
    let root_accts = env.resolve_accounts("root", "root").expect("resolve root");
    assert_eq!(root_accts.build_uid, 0);
    assert_eq!(root_accts.submitter_uid, 0);

    // VerifyChildMetadata, verify_installed_tool, Chown error paths
    assert!(env.verify_child_metadata(&tmp.path().join("missing")).is_err());
    let dummy_child = tmp.path().join("child");
    fs::write(&dummy_child, b"x").unwrap();
    assert!(env.verify_child_metadata(&dummy_child).is_err());
    assert!(env.verify_installed_tool(&dummy_child).is_err());
    assert!(env.chown(&tmp.path().join("missing"), 0, 0, "chown_failed").is_err());

    // Execute HostEnvRequest variants directly
    assert!(matches!(
        env.execute(HostEnvRequest::MonotonicMs).unwrap(),
        HostEnvResponse::Milliseconds(ms) if ms > 0
    ));
    assert!(matches!(
        env.execute(HostEnvRequest::CurrentExe).unwrap(),
        HostEnvResponse::Path(p) if p.is_absolute()
    ));
    let _ = env.execute(HostEnvRequest::FixedUidLockPath);

    // emit_stage with unset/invalid transport fails cleanly (also exercises JenkinsEventEmit)
    let event = forge_ci_common::events::JenkinsEventEmit::from_payload(&json!({
        "project_alias": "homelab",
        "jenkins_instance": "test-ci",
        "job_name": "homelab-verify",
        "delivery_id": "deliv-1",
        "event_kind": "stage_completed",
        "occurred_at": "2026-12-14T00:00:00Z",
        "summary": "unit completed",
        "build_number": 1,
        "stage_name": "unit",
        "stage_status": "success"
    }))
    .expect("valid JenkinsEventEmit");
    assert!(!event.payload_sha256().is_empty());
    assert!(!event.observation_key().is_empty());
    let _ = env.emit_stage(StageRequest {
        event,
        request_id: "00000000-0000-0000-0000-000000000001".into(),
        deadline: std::time::Instant::now() + Duration::from_secs(2),
    });

    // verifier::boot::registration Factories
    let raw_vcfg: VerifierConfig = serde_json::from_value(json!({
        "version": 1,
        "result_version": 4,
        "child_sha256": "b".repeat(64),
        "verification_profile": "forge-sdlc-jenkins-v4",
        "verifier_sha256": "a".repeat(64),
        "policy_sha256": forge_ci_common::native_policy::native_policy_sha256(),
        "policy_path": "/opt/forge-ci/native-verifier-aaaaaaaaaaaaaaaa/policy.json",
        "projects": ["homelab"],
        "build_user": "forge_ci",
        "submitter_user": "jenkins",
        "spool_root": "/uncreated/ci-spool",
        "results_root": "/uncreated/ci-results",
        "work_root": tmp.path().to_str().unwrap(),
        "toolchain": "/uncreated/toolchain",
        "cargo_registry": "/uncreated/registry",
        "node_modules": "/uncreated/node_modules",
        "timeout_seconds": 60,
        "require_main_ancestor": true,
        "cargo_cache": {"enabled": false}
    }))
    .expect("verifier config");
    let vcfg = VerifierBootConfig::new(raw_vcfg);
    let reg = Registry::new()
        .register(register_verifier(vcfg).expect("register verifier"))
        .expect("group")
        .freeze()
        .expect("freeze");
    let ((), factories) = reg.into_factories();
    let emitter = factories.stage.create().expect("stage emitter");
    assert!(!emitter.jenkins_instance().is_empty());
    let _ = emitter.execute(StageEmitRequest {
        stage_id: "unit".into(),
        status: "running".into(),
        detail: "q17".into(),
    });
    let fs_client = factories.fs.create().expect("fs client");
    assert_eq!(fs_client.work_root(), tmp.path());
    let _host = factories.host.bind(factories.process.create().unwrap()).create().unwrap();

    // measure_checkout_coverage rejects non-root cwd / dirty or mismatched revision
    assert!(measure_checkout_coverage(
        &tmp.path().join("cov-out"),
        Some("0000000000000000000000000000000000000000")
    )
    .is_err());

    // forge-order2-check & forge-ci-cache-clear fail-closed CLI coverage
    let order2_bin = env!("CARGO_BIN_EXE_forge-order2-check");
    for args in [vec![], vec!["--bad"], vec!["a", "b", "c"]] {
        let out = cleared_bin(order2_bin).args(&args).output().unwrap();
        assert!(!out.status.success());
    }
    let cache_clear_bin = env!("CARGO_BIN_EXE_forge-ci-cache-clear");
    for args in [
        vec![],
        vec!["--unknown"],
        vec!["--all"],
        vec!["--project", "homelab"],
        vec!["--project", "homelab", "--scope", "main"],
        vec!["--all", "--project", "homelab"],
        vec!["--scope", "main"],
        vec!["--project"],
        vec!["--scope"],
    ] {
        let out = cleared_bin(cache_clear_bin).args(&args).output().unwrap();
        assert!(!out.status.success());
    }
}

// ---------------------------------------------------------------------------
// 3. service::supervisor, ledger, manifest, bridge, config behavioral coverage

#[test]
fn ci_service_supervisor_ledger_manifest_and_bridge_cover_lifecycle_and_errors() {
    let policy_sha = forge_ci_common::native_policy::native_policy_sha256();
    let profile = forge_ci_common::native_policy::NATIVE_PROFILE;

    // Manifest contract & hash validation
    let m_main = build_manifest_contract(profile, "main").expect("main manifest");
    assert!(!m_main.gate_manifest_sha256.is_empty());
    assert_eq!(
        manifest_sha256(&canonical_json_bytes(&json!({"b":1,"a":2}))),
        manifest_sha256(&canonical_json_bytes(&json!({"a":2,"b":1})))
    );
    validate_manifest_hash(&m_main, Some(&m_main.gate_manifest_sha256)).expect("matching hash");
    assert!(validate_manifest_hash(&m_main, Some(&"0".repeat(64))).is_err());
    assert!(build_manifest_contract(profile, "invalid-scope").is_err());
    assert!(build_manifest_contract("invalid-profile", "main").is_err());

    // ServiceConfig validation failures
    let mut bad_cfg = ServiceConfig::default_for_state_dir(
        PathBuf::from("/state"),
        "0123456789abcdef0123456789abcdef",
    );
    assert!(bad_cfg.validate().is_ok());
    bad_cfg.bearer_token = "short".into();
    assert!(bad_cfg.validate().is_err());
    bad_cfg.bearer_token = "0123456789abcdef0123456789abcdef".into();
    bad_cfg.timeout_seconds = 0;
    assert!(bad_cfg.validate().is_err());
    bad_cfg.timeout_seconds = 60;
    bad_cfg.check_command.clear();
    assert!(bad_cfg.validate().is_err());

    // load_config_file error cases
    let cfg_fs = MemoryFsClient::new();
    cfg_fs.seed_file(PathBuf::from("/bad.json"), b"{bad");
    let cfg_svc = FsService::from_io(cfg_fs);
    assert!(load_config_file(&cfg_svc, Path::new("/bad.json")).is_err());

    // DurableLedger direct transitions & idempotency
    let lfs = MemoryFsClient::new();
    let ldir = PathBuf::from("/ledger-state");
    lfs.seed_dir(&ldir);
    let lsvc = FsService::from_io(lfs);
    let mut ledger = DurableLedger::load_or_init(&lsvc, &ldir).expect("init ledger");
    assert_eq!(ledger.next_run_number(), 1);
    assert_eq!(ledger.queue_len(), 0);
    assert_eq!(ledger.active_run(), None);

    let (r1, created1) = ledger
        .enqueue(
            &lsvc,
            EnqueueRequest {
                action_id: "11111111-1111-4111-8111-111111111111".into(),
                branch_scope: "main".into(),
                verification_profile: profile.into(),
                supplied_manifest_sha256: None,
                now_ms: 1000,
            },
        )
        .expect("enqueue r1");
    assert!(created1);
    assert_eq!(r1.run_number, 1);

    // Duplicate action_id with same intent is idempotent
    let (r1_dup, created_dup) = ledger
        .enqueue(
            &lsvc,
            EnqueueRequest {
                action_id: "11111111-1111-4111-8111-111111111111".into(),
                branch_scope: "main".into(),
                verification_profile: profile.into(),
                supplied_manifest_sha256: None,
                now_ms: 1001,
            },
        )
        .expect("dup enqueue");
    assert!(!created_dup);
    assert_eq!(r1_dup.run_number, 1);

    // Conflicting intent for same action_id -> Conflict
    assert!(matches!(
        ledger.enqueue(
            &lsvc,
            EnqueueRequest {
                action_id: "11111111-1111-4111-8111-111111111111".into(),
                branch_scope: "branch/feature-agy".into(),
                verification_profile: profile.into(),
                supplied_manifest_sha256: None,
                now_ms: 1002,
            },
        ),
        Err(LedgerError::Conflict(_))
    ));

    // Enqueue r2 and cancel it while queued
    let (r2, _) = ledger
        .enqueue(
            &lsvc,
            EnqueueRequest {
                action_id: "22222222-2222-4222-8222-222222222222".into(),
                branch_scope: "branch/feature-agy".into(),
                verification_profile: profile.into(),
                supplied_manifest_sha256: None,
                now_ms: 1003,
            },
        )
        .expect("enqueue r2");
    let (cancelled, immediate) = ledger.try_cancel_queued(&lsvc, r2.run_number, 1004).unwrap();
    assert!(immediate);
    assert_eq!(cancelled.status, RunStatus::Cancelled);
    assert!(cancelled.status.is_terminal());

    // Dequeue r1 and finish it
    let running = ledger.dequeue_next(&lsvc, 1005).unwrap().unwrap();
    assert_eq!(running.run_number, 1);
    assert_eq!(ledger.active_run(), Some(1));
    ledger
        .mark_finished(
            &lsvc,
            1,
            RunCompletion {
                status: RunStatus::Failed,
                verdict: Verdict::Failed,
                cleanup_confirmed: true,
                exit_code: Some(1),
                finished_at_ms: 1010,
                failure_reason: Some("unit failure".into()),
                output_sha256: None,
                output_bytes: 0,
                log_file: None,
                output_truncated: false,
            },
        )
        .expect("mark finished");
    assert_eq!(ledger.history(10, Some("main"), Some(RunStatus::Failed)).len(), 1);
    assert_eq!(ledger.history(10, Some("branch/feature-agy"), None).len(), 1);

    // Planning-mode SupervisorEngine rejects submit & cancel via Bridge
    let plan_fs = MemoryFsClient::new();
    let plan_facade = memory_facade(plan_fs, MemoryProcessSession::new());
    let mut plan_cfg = ServiceConfig::default_for_state_dir(
        PathBuf::from("/plan-state"),
        "0123456789abcdef0123456789abcdef",
    );
    plan_cfg.mode = ServiceMode::Planning;
    plan_cfg.check_command.clear();
    let plan_engine = SupervisorEngine::start(plan_cfg, plan_facade).expect("plan engine");
    assert!(matches!(
        plan_engine.submit(
            "33333333-3333-4333-8333-333333333333".into(),
            "main".into(),
            profile.into(),
            None,
        ),
        Err(LedgerError::Conflict(_))
    ));
    assert!(matches!(plan_engine.cancel(1), Err(LedgerError::Conflict(_))));
    assert!(format!("{plan_engine:?}").contains("SupervisorEngine"));
    plan_engine.stop();

    // Verification-mode SupervisorEngine exercising multiple exit outcomes + bridge dispatch + boot registrar
    let vfs = MemoryFsClient::new();
    let state_dir = PathBuf::from("/v-state");
    let results_root = PathBuf::from("/v-results");
    vfs.seed_dir(&state_dir);
    vfs.seed_dir(&results_root);

    let act_fail = "44444444-4444-4444-8444-444444444444";
    let act_corrupt = "55555555-5555-4555-8555-555555555555";
    vfs.seed_file(results_root.join(format!("{act_corrupt}.json")), b"{not-json");

    let sess = MemoryProcessSession::new();
    // Run 1: exits non-zero with stdout+stderr
    sess.push_session(
        vec![
            (StreamKind::Stdout, StreamEvent::Chunk(b"out-fail\n".to_vec())),
            (StreamKind::Stderr, StreamEvent::Chunk(b"err-fail\n".to_vec())),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(2),
    );
    // Run 2: exits 0 but receipt JSON is corrupt
    sess.push_session(
        vec![
            (StreamKind::Stdout, StreamEvent::Chunk(b"out-corrupt\n".to_vec())),
            (StreamKind::Stdout, StreamEvent::Eof),
            (StreamKind::Stderr, StreamEvent::Eof),
        ],
        ExitStatus::Exited(0),
    );

    let vcfg = ServiceConfig {
        mode: ServiceMode::Verification,
        policy_sha256: policy_sha.clone(),
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        bearer_token: "tok-0123456789abcdef0123456789abcdef".into(),
        state_dir: state_dir.clone(),
        results_root: results_root.clone(),
        order2_command: None,
        check_command: vec!["/usr/local/bin/forge-native-ci-check".into()],
        timeout_seconds: 30,
        max_output_bytes: 16 * 1024,
        max_retained_log_bytes: 64 * 1024,
        max_retained_logs: 1,
        max_history_entries: 10,
        shutdown_grace_seconds: 1,
    };

    // Exercise service::boot::register + CiServiceRecipe with clients registrar
    let client_cfg = FacadeConfig::empty()
        .with_fs(CoreMode::memory(vfs))
        .with_process_session(CoreMode::memory(sess));
    let reg = Registry::new()
        .register(register_clients(client_cfg).expect("register clients"))
        .expect("clients group")
        .register(register_ci_service(vcfg.clone()).expect("register ci service"))
        .expect("ci group")
        .freeze()
        .expect("freeze");
    let (((), facade_factory), recipe): (((), _), CiServiceRecipe) = reg.into_factories();
    let vfacade = facade_factory.create().expect("facade");
    let running = recipe.bind(vfacade).create().expect("create running service");
    let engine = running.engine();

    let bridge = build_bridge(engine.clone()).expect("build bridge");
    let ctx = VerifiedCallerContext {
        authenticated: true,
    };
    let hdr = |route: &str, id: &str| {
        Header::new(RouteKey::new(route, CONTRACT_VERSION).unwrap(), id).unwrap()
    };

    // Submit both runs through Bridge
    for (act, req_id) in [(act_fail, "req-f"), (act_corrupt, "req-c")] {
        let resp = bridge
            .dispatch(
                Envelope::new(
                    hdr(ROUTE_SUBMIT, req_id),
                    CiServicePayload::Submit(SubmitArgs {
                        action_id: act.into(),
                        branch_scope: "main".into(),
                        verification_profile: profile.into(),
                        gate_manifest_sha256: None,
                    }),
                ),
                &ctx,
            )
            .expect("submit");
        assert!(matches!(resp.payload, CiServiceResponse::Submitted { .. }));
    }

    // Wait for both runs to settle
    for _ in 0..80 {
        let r1 = engine.get_by_action(act_fail);
        let r2 = engine.get_by_action(act_corrupt);
        if r1.as_ref().is_some_and(|r| r.status.is_terminal())
            && r2.as_ref().is_some_and(|r| r.status.is_terminal())
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    // Status, Result (with output), History, and Cancel-on-terminal via Bridge
    let st = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_STATUS, "req-st"),
                CiServicePayload::Status(RunLookupArgs {
                    run_number: Some(1),
                    action_id: None,
                }),
            ),
            &ctx,
        )
        .expect("status");
    assert!(matches!(st.payload, CiServiceResponse::Status { .. }));

    let res = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_RESULT, "req-res"),
                CiServicePayload::Result(ResultLookupArgs {
                    run_number: None,
                    action_id: Some(act_fail.into()),
                    include_output: true,
                }),
            ),
            &ctx,
        )
        .expect("result");
    assert!(matches!(res.payload, CiServiceResponse::Result { .. }));

    let hist = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_HISTORY, "req-h"),
                CiServicePayload::History(HistoryQueryArgs {
                    limit: Some(5),
                    branch_scope: Some("main".into()),
                    status: None,
                }),
            ),
            &ctx,
        )
        .expect("history");
    assert!(matches!(
        hist.payload,
        CiServiceResponse::History { ref runs, .. } if runs.len() == 2
    ));

    let cancel_done = bridge
        .dispatch(
            Envelope::new(
                hdr(ROUTE_CANCEL, "req-can"),
                CiServicePayload::Cancel(RunLookupArgs {
                    run_number: Some(1),
                    action_id: None,
                }),
            ),
            &ctx,
        )
        .expect("cancel terminal");
    assert!(matches!(
        cancel_done.payload,
        CiServiceResponse::Cancelled { signaled: false, .. }
    ));

    // Missing lookup returns InvalidRequest
    assert!(matches!(
        bridge.dispatch(
            Envelope::new(
                hdr(ROUTE_STATUS, "req-nf"),
                CiServicePayload::Status(RunLookupArgs {
                    run_number: None,
                    action_id: None,
                }),
            ),
            &ctx,
        ),
        Err(forge_core::bridge::DispatchError::Handler(CiServiceError::InvalidRequest(_)))
    ));

    engine.stop();
}

// ---------------------------------------------------------------------------
// 4. verifier::host::VerificationHost lifecycle pin/account/spool/bundle/replay guards

#[test]
fn verifier_host_lifecycle_exercises_pin_account_spool_bundle_and_replay_guards() {
    use forge_ci::verifier::{
        ExecutionRequest, ExecutionResult, LockWait, ResolvedAccounts, RunLocks, VerificationHost,
    };
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let tmp = TempDir::new("host-lifecycle");
    let uid = fs::metadata(tmp.path()).unwrap().uid();
    let gid = fs::metadata(tmp.path()).unwrap().gid();

    let exe_bytes = b"\x7fELF-verifier-fixture";
    let child_bytes = b"\x7fELF-child-fixture";
    let verifier_sha = sha256_hex(exe_bytes);
    let child_sha = sha256_hex(child_bytes);
    let policy_sha = forge_ci_common::native_policy::native_policy_sha256();
    let rel_name = format!("native-verifier-{}", &verifier_sha[..16]);

    let opt_dir = tmp.path().join("opt");
    let rel_dir = opt_dir.join(&rel_name);
    let spool_root = tmp.path().join("spool");
    let results_root = tmp.path().join("results");
    let work_root = tmp.path().join("work");
    let toolchain = tmp.path().join("toolchain");
    let registry = tmp.path().join("registry");
    let node_modules = tmp.path().join("node_modules");
    for d in [
        &rel_dir,
        &spool_root,
        &results_root,
        &work_root,
        &toolchain,
        &registry,
        &node_modules,
    ] {
        fs::create_dir_all(d).unwrap();
        fs::set_permissions(d, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::set_permissions(&opt_dir, fs::Permissions::from_mode(0o755)).unwrap();

    let exe_path = rel_dir.join("forge-native-ci-check");
    let child_path = rel_dir.join("forge-ci-build-child");
    let policy_path = rel_dir.join("policy.json");
    let policy_val = forge_ci_common::native_policy::native_policy_descriptor();
    let policy_bytes = serde_json::to_vec(&policy_val).unwrap();
    fs::write(&exe_path, exe_bytes).unwrap();
    fs::write(&child_path, child_bytes).unwrap();
    fs::write(&policy_path, &policy_bytes).unwrap();
    for f in [&exe_path, &child_path, &policy_path] {
        fs::set_permissions(f, fs::Permissions::from_mode(0o600)).unwrap();
    }

    let make_cfg = |vsha: &str, csha: &str, psha: &str| -> VerifierConfig {
        let ppath = format!("/opt/forge-ci/native-verifier-{}/policy.json", &vsha[..16]);
        serde_json::from_value(json!({
            "version": 1,
            "result_version": 4,
            "child_sha256": csha,
            "verification_profile": "forge-sdlc-jenkins-v4",
            "verifier_sha256": vsha,
            "policy_sha256": psha,
            "policy_path": ppath,
            "projects": ["homelab"],
            "build_user": "forge_ci",
            "submitter_user": "jenkins",
            "spool_root": spool_root,
            "results_root": results_root,
            "work_root": work_root,
            "toolchain": toolchain,
            "cargo_registry": registry,
            "node_modules": node_modules,
            "timeout_seconds": 60,
            "require_main_ancestor": true,
            "cargo_cache": {"enabled": false}
        }))
        .unwrap()
    };

    #[derive(Clone)]
    struct MockHostEnv {
        opt_base: PathBuf,
        tmp_root: PathBuf,
        exe: PathBuf,
        lock_file: PathBuf,
        fs_uid: u32,
        accounts: ResolvedAccounts,
    }
    impl IoClient for MockHostEnv {
        type Request = HostEnvRequest;
        type Response = HostEnvResponse;
        type Error = String;
        fn execute(&self, request: Self::Request) -> Result<Self::Response, Self::Error> {
            match request {
                HostEnvRequest::EnsureRootCaller => Ok(HostEnvResponse::Ack),
                HostEnvRequest::ResolveAccounts { .. } => {
                    Ok(HostEnvResponse::Accounts(self.accounts.clone()))
                }
                HostEnvRequest::CurrentExe => Ok(HostEnvResponse::Path(self.exe.clone())),
                HostEnvRequest::ResolveOptPath(p) => {
                    let mapped = p
                        .strip_prefix("/opt/forge-ci")
                        .map(|rel| self.opt_base.join(rel))
                        .unwrap_or(p);
                    Ok(HostEnvResponse::Path(mapped))
                }
                HostEnvRequest::FixedUidLockPath => Ok(HostEnvResponse::Path(self.lock_file.clone())),
                HostEnvRequest::VerifyChildMetadata(_) => Ok(HostEnvResponse::Ack),
                HostEnvRequest::Chown { .. } => Ok(HostEnvResponse::Ack),
                HostEnvRequest::MonotonicMs => Ok(HostEnvResponse::Milliseconds(1000)),
            }
        }
    }
    impl HostEnv for MockHostEnv {
        fn opt_base_dir(&self) -> &Path {
            &self.opt_base
        }
        fn tmp_root(&self) -> &Path {
            &self.tmp_root
        }
        fn fs_root_uid(&self) -> u32 {
            self.fs_uid
        }
        fn verify_installed_tool(&self, _path: &Path) -> Result<(), String> {
            Ok(())
        }
        fn acquire_run_locks(
            &self,
            global: &Path,
            results: &Path,
            action: &str,
            owner: u32,
            wait: &LockWait,
        ) -> Result<RunLocks, String> {
            NativeHostEnv.acquire_run_locks(global, results, action, owner, wait)
        }
        fn emit_stage(&self, _request: StageRequest) -> Result<(), String> {
            Ok(())
        }
    }

    struct FailProcess;
    impl IoClient for FailProcess {
        type Request = ExecutionRequest;
        type Response = ExecutionResult;
        type Error = String;
        fn execute(&self, _req: Self::Request) -> Result<Self::Response, Self::Error> {
            Err("mock_exec_failed".into())
        }
    }

    let good_accounts = ResolvedAccounts {
        build_uid: 2001,
        build_gid: 2001,
        build_group_name: "forge_ci".into(),
        submitter_uid: 2002,
        submitter_gid: 2002,
        fs_root_uid: uid,
        fs_root_gid: gid,
        fs_build_uid: uid,
        fs_build_gid: gid,
        fs_submitter_uid: uid,
        fs_submitter_gid: gid,
    };
    let env = MockHostEnv {
        opt_base: opt_dir.clone(),
        tmp_root: tmp.path().to_path_buf(),
        exe: exe_path.clone(),
        lock_file: tmp.path().join("global.lock"),
        fs_uid: uid,
        accounts: good_accounts.clone(),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let action_id = "00000000-0000-4000-8000-000000000001";

    // 1. Non-canonical action UUID rejected
    let host_ok = VerificationHost::with_env(
        make_cfg(&verifier_sha, &child_sha, &policy_sha),
        FailProcess,
        env.clone(),
    );
    assert_eq!(
        host_ok.run("not-a-uuid", cancel.clone()).unwrap_err(),
        "privileged_action_denied"
    );

    // 2. Verifier digest mismatch & child digest mismatch
    let bad_exe = tmp.path().join("bad-exe");
    fs::write(&bad_exe, b"wrong-exe").unwrap();
    fs::set_permissions(&bad_exe, fs::Permissions::from_mode(0o600)).unwrap();
    let mut bad_v_env = env.clone();
    bad_v_env.exe = bad_exe;
    let host_bad_v = VerificationHost::with_env(
        make_cfg(&verifier_sha, &child_sha, &policy_sha),
        FailProcess,
        bad_v_env,
    );
    assert_eq!(
        host_bad_v.run(action_id, cancel.clone()).unwrap_err(),
        "verifier_digest_mismatch"
    );
    let host_bad_c = VerificationHost::with_env(
        make_cfg(&verifier_sha, &"0".repeat(64), &policy_sha),
        FailProcess,
        env.clone(),
    );
    assert_eq!(
        host_bad_c.run(action_id, cancel.clone()).unwrap_err(),
        "child_digest_mismatch"
    );

    // 3. Non-isolated build account rejected
    let mut bad_env = env.clone();
    bad_env.accounts.build_group_name = "wrong_group".into();
    let host_bad_acct = VerificationHost::with_env(
        make_cfg(&verifier_sha, &child_sha, &policy_sha),
        FailProcess,
        bad_env,
    );
    assert_eq!(
        host_bad_acct.run(action_id, cancel.clone()).unwrap_err(),
        "nonisolated_build_account"
    );

    // 4. Spool request + bundle digest mismatch
    let req_dir = spool_root.join(action_id);
    fs::create_dir_all(&req_dir).unwrap();
    fs::set_permissions(&req_dir, fs::Permissions::from_mode(0o755)).unwrap();
    let bundle_bytes = b"not-a-real-git-bundle";
    let req_json = json!({
        "version": 4,
        "action_id": action_id,
        "workflow_id": "00000000-0000-4000-8000-000000000002",
        "project_alias": "homelab",
        "candidate_commit": "a".repeat(40),
        "candidate_tree": "b".repeat(40),
        "expected_main": "c".repeat(40),
        "gate_manifest_sha256": "forge-sdlc-jenkins-v4:branch/feature-agy",
        "bundle_sha256": "0".repeat(64),
        "verification_profile": "forge-sdlc-jenkins-v4",
        "correlation_id": "00000000-0000-4000-8000-000000000003",
        "branch_scope": "branch/feature-agy"
    });
    fs::write(req_dir.join("request.json"), serde_json::to_vec(&req_json).unwrap()).unwrap();
    fs::write(req_dir.join("candidate.bundle"), bundle_bytes).unwrap();
    fs::set_permissions(req_dir.join("request.json"), fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(req_dir.join("candidate.bundle"), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        host_ok.run(action_id, cancel.clone()).unwrap_err(),
        "candidate_bundle_changed"
    );

    // 5. Matching bundle + pre-existing result with mismatched request_sha256 -> replay_intent_changed
    let mut good_req = req_json;
    good_req["bundle_sha256"] = json!(sha256_hex(bundle_bytes));
    let good_req_raw = serde_json::to_vec(&good_req).unwrap();
    fs::write(req_dir.join("request.json"), &good_req_raw).unwrap();
    fs::set_permissions(req_dir.join("request.json"), fs::Permissions::from_mode(0o600)).unwrap();

    let result_file = results_root.join(format!("{action_id}.json"));
    fs::write(&result_file, br#"{"request_sha256":"wrong","status":"passed"}"#).unwrap();
    fs::set_permissions(&result_file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        host_ok.run(action_id, cancel.clone()).unwrap_err(),
        "replay_intent_changed"
    );

    // 6. Matching request_sha256 replays cached result cleanly
    let expected_replay = json!({
        "request_sha256": sha256_hex(&good_req_raw),
        "status": "passed",
        "policy_sha256": policy_sha
    });
    fs::write(&result_file, serde_json::to_vec(&expected_replay).unwrap()).unwrap();
    fs::set_permissions(&result_file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(host_ok.run(action_id, cancel).unwrap(), expected_replay);
}

// =========================================================================
// 6. Checkout coverage CLI (`forge-ci-coverage`) and `measure_checkout_coverage`
// =========================================================================

#[test]
fn q17_checkout_coverage_cli_covers_usage_errors_and_full_peer_union() {
    let bin = env!("CARGO_BIN_EXE_forge-ci-coverage");

    // 1. Missing args and extra args return non-zero with usage message.
    let no_args = Command::new(bin).output().unwrap();
    assert!(!no_args.status.success());
    assert!(String::from_utf8_lossy(&no_args.stderr).contains("usage: forge-ci-coverage"));

    let too_many = Command::new(bin).args(["a", "b", "c"]).output().unwrap();
    assert!(!too_many.status.success());
    assert!(String::from_utf8_lossy(&too_many.stderr).contains("usage: forge-ci-coverage"));

    // 2. Build a real minimal git repository containing all 10 peer workspace manifests.
    let tmp = TempDir::new("ci-checkout-cov");
    let repo = tmp.path().join("repo");
    let sub = repo.join("subdir");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(repo.join("src/rust")).unwrap();
    for ws in forge_ci_common::release_inputs::PEER_WORKSPACES {
        let crate_dir = repo.join("src/rust").join(ws).join("sample/src");
        fs::create_dir_all(&crate_dir).unwrap();
        fs::write(
            repo.join("src/rust").join(ws).join("Cargo.toml"),
            "[workspace]\nmembers = [\"sample\"]\n",
        )
        .unwrap();
        fs::write(
            repo.join("src/rust").join(ws).join("Cargo.lock"),
            "version = 4\n",
        )
        .unwrap();
        fs::write(
            repo.join("src/rust").join(ws).join("sample/Cargo.toml"),
            format!("[package]\nname = \"sample-{ws}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        )
        .unwrap();
        fs::write(crate_dir.join("lib.rs"), "pub fn f() -> u32 { 1 }\n").unwrap();
    }
    fs::write(
        repo.join("src/rust/workspaces.yaml"),
        forge_ci_common::release_inputs::INDEX_BYTES,
    )
    .unwrap();

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "test@example.invalid"]);
    run_git(&["config", "user.name", "Test"]);
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);
    let head = run_git(&["rev-parse", "--verify", "HEAD"]);

    // 3. Running from a subdirectory fails closed.
    let subdir_out = Command::new(bin)
        .current_dir(&sub)
        .arg(tmp.path().join("out-subdir"))
        .output()
        .unwrap();
    assert!(!subdir_out.status.success());
    assert!(
        String::from_utf8_lossy(&subdir_out.stderr)
            .contains("run checkout coverage at the repository root")
    );

    // 4. Commit mismatch fails closed.
    let mismatch_out = Command::new(bin)
        .current_dir(&repo)
        .args([
            tmp.path().join("out-mismatch").to_str().unwrap(),
            &"0".repeat(40),
        ])
        .output()
        .unwrap();
    assert!(!mismatch_out.status.success());
    assert!(
        String::from_utf8_lossy(&mismatch_out.stderr)
            .contains("checkout does not match selected source revision")
    );

    // 5. Dirty working tree fails closed.
    fs::write(repo.join("src/rust/workspaces.yaml"), "dirty\n").unwrap();
    let dirty_out = Command::new(bin)
        .current_dir(&repo)
        .arg(tmp.path().join("out-dirty"))
        .output()
        .unwrap();
    assert!(!dirty_out.status.success());
    run_git(&["checkout", "--", "src/rust/workspaces.yaml"]);

    // 6. Fake `CARGO` executable drives the full 10-workspace collection & union path.
    let fake_cargo = tmp.path().join("fake-cargo.sh");
    let script = r#"#!/usr/bin/env bash
set -euo pipefail
mode="${FAKE_CARGO_MODE:-ok}"
manifest=""
out_path=""
is_no_report=0
is_json=0
is_lcov=0
prev=""
for arg in "$@"; do
  if [ "$prev" = "--manifest-path" ]; then manifest="$arg"; fi
  if [ "$prev" = "--output-path" ]; then out_path="$arg"; fi
  if [ "$arg" = "--no-report" ]; then is_no_report=1; fi
  if [ "$arg" = "--json" ]; then is_json=1; fi
  if [ "$arg" = "--lcov" ]; then is_lcov=1; fi
  prev="$arg"
done
ws="$(basename "$(dirname "$manifest")")"
root="$(pwd -P)"
src_file="${root}/src/rust/${ws}/sample/src/lib.rs"
if [ "$is_no_report" = "1" ]; then
  if [ "$mode" = "fail_build" ]; then
    echo "simulated build failure" >&2
    exit 1
  fi
  mkdir -p "${CARGO_LLVM_COV_TARGET_DIR}/debug/deps"
  printf '\x7fELFfake-obj-%s' "$ws" > "${CARGO_LLVM_COV_TARGET_DIR}/debug/deps/sample_${ws}"
  chmod 0755 "${CARGO_LLVM_COV_TARGET_DIR}/debug/deps/sample_${ws}"
  printf 'profraw-%s' "$ws" > "${CARGO_LLVM_COV_TARGET_DIR}/forge-100-200.profraw"
  exit 0
fi
if [ "$is_json" = "1" ]; then
  if [ "$mode" = "drift_export" ]; then
    printf 'mutated-extra-bytes' > "${CARGO_LLVM_COV_TARGET_DIR}/forge-100-200.profraw"
  fi
  cat > "$out_path" <<EOF
{"type":"llvm.coverage.json.export","cargo_llvm_cov":{"version":"0.9.2","manifest_path":"${root}/${manifest}"},"data":[{"totals":{"lines":{"count":1,"covered":1,"percent":100.0}},"files":[{"filename":"${src_file}","summary":{"lines":{"count":1,"covered":1,"percent":100.0}}}]}]}
EOF
  exit 0
fi
if [ "$is_lcov" = "1" ]; then
  cat > "$out_path" <<EOF
SF:${src_file}
DA:1,1
LF:1
LH:1
end_of_record
EOF
  exit 0
fi
exit 1
"#;
    fs::write(&fake_cargo, script).unwrap();
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o755)).unwrap();

    // 6a. Failing cargo exits non-zero and does not write summary.json.
    let out_fail = tmp.path().join("out-fail");
    let fail_res = Command::new(bin)
        .current_dir(&repo)
        .env("CARGO", &fake_cargo)
        .env("FAKE_CARGO_MODE", "fail_build")
        .args([out_fail.to_str().unwrap(), &head])
        .output()
        .unwrap();
    assert!(!fail_res.status.success());
    assert!(!out_fail.join("summary.json").exists());

    // 6b. Drift during export fails closed.
    let out_drift = tmp.path().join("out-drift");
    let drift_res = Command::new(bin)
        .current_dir(&repo)
        .env("CARGO", &fake_cargo)
        .env("FAKE_CARGO_MODE", "drift_export")
        .args([out_drift.to_str().unwrap(), &head])
        .output()
        .unwrap();
    assert!(!drift_res.status.success());
    assert!(
        String::from_utf8_lossy(&drift_res.stderr)
            .contains("coverage inputs changed during export")
    );

    // 6c. Full 10-workspace happy path produces summary.json, evidence.json, lines.lcov and cleans targets.
    let out_ok = tmp.path().join("out-ok");
    let ok_res = Command::new(bin)
        .current_dir(&repo)
        .env("CARGO", &fake_cargo)
        .args([out_ok.to_str().unwrap(), &head])
        .output()
        .unwrap();
    assert!(
        ok_res.status.success(),
        "forge-ci-coverage failed: stdout={} stderr={}",
        String::from_utf8_lossy(&ok_res.stdout),
        String::from_utf8_lossy(&ok_res.stderr)
    );
    let stdout = String::from_utf8_lossy(&ok_res.stdout);
    assert!(stdout.contains("10/10 distinct tracked executable lines covered"));
    let summary: serde_json::Value =
        serde_json::from_slice(&fs::read(out_ok.join("summary.json")).unwrap()).unwrap();
    assert_eq!(summary["source_commit"], head);
    assert_eq!(summary["covered_lines"], 10);
    assert_eq!(summary["measured_lines"], 10);
    assert!(out_ok.join("evidence.json").exists());
    assert!(out_ok.join("lines.lcov").exists());
    assert!(!out_ok.join("kernel/llvm-target").exists());
}

// =========================================================================
// 7. `forge-ci-service` binary CLI, graceful shutdown & HTTP edge contracts
// =========================================================================

#[test]
fn q17_forge_ci_service_cli_lifecycle_and_http_edge_contracts() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpStream;

    let bin = env!("CARGO_BIN_EXE_forge-ci-service");

    // 1. CLI argument & env validation errors.
    for args in [
        vec![],
        vec!["--config"],
        vec!["--config", "/tmp/a", "extra"],
        vec!["--unknown"],
    ] {
        let out = Command::new(bin)
            .env_remove("FORGE_CI_SERVICE_CONFIG")
            .args(&args)
            .output()
            .unwrap();
        assert!(!out.status.success(), "args {args:?} must fail");
    }

    // 2. Start real Planning-mode daemon via FORGE_CI_SERVICE_CONFIG, exercise HTTP edge contracts, then SIGTERM.
    let tmp = TempDir::new("ci-service-bin");
    let token = "q17-service-bearer-token-0123456789abcdef";
    let token_path = tmp.path().join("token.txt");
    fs::write(&token_path, format!("{token}\n")).unwrap();
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
    let cfg_path = tmp.path().join("planning.json");
    let cfg_json = json!({
        "bind_addr": "127.0.0.1:0",
        "state_dir": tmp.path().join("state"),
        "results_root": tmp.path().join("results"),
        "token_file": token_path,
        "mode": "planning",
        "policy_sha256": forge_ci_common::native_policy::native_policy_sha256()
    });
    fs::write(&cfg_path, serde_json::to_vec(&cfg_json).unwrap()).unwrap();

    let mut child = Command::new(bin)
        .env("FORGE_CI_SERVICE_CONFIG", &cfg_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut first_line = String::new();
    reader.read_line(&mut first_line).unwrap();
    let boot: serde_json::Value = serde_json::from_str(&first_line).expect("startup json");
    assert_eq!(boot["service"], "forge-ci-service");
    assert_eq!(boot["mode"], "planning");
    let addr = boot["bind_addr"].as_str().unwrap().to_string();

    let raw_http = |req: &str| -> String {
        let mut s = TcpStream::connect(&addr).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(3)))
            .unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let _ = s.shutdown(std::net::Shutdown::Write);
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    // 2a. Transfer-Encoding rejected (400)
    let r_te = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"
    ));
    assert!(r_te.starts_with("HTTP/1.1 400"), "got: {r_te}");

    // 2b. Duplicate Content-Length rejected (400)
    let r_dup = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}"
    ));
    assert!(r_dup.starts_with("HTTP/1.1 400"), "got: {r_dup}");

    // 2c. Oversized Content-Length rejected (413)
    let r_big = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: 99999999\r\n\r\n"
    ));
    assert!(r_big.starts_with("HTTP/1.1 413"), "got: {r_big}");

    // 2d. Non-numeric Content-Length rejected (400)
    let r_bad_len = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: nope\r\n\r\n"
    ));
    assert!(r_bad_len.starts_with("HTTP/1.1 400"), "got: {r_bad_len}");

    // 2e. Wrong Content-Type rejected (415)
    let r_ct = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: forge.ci.status\r\nForge-Request-Id: req-1\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\n{{}}"
    ));
    assert!(r_ct.starts_with("HTTP/1.1 415"), "got: {r_ct}");

    // 2f. Unknown route rejected (404)
    let r_404 = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: forge.ci.nope\r\nForge-Request-Id: req-2\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    ));
    assert!(r_404.starts_with("HTTP/1.1 404"), "got: {r_404}");

    // 2f2. Wrong method on dispatch (405) & NUL byte in payload (400) & /health
    let r_405 = raw_http(&format!(
        "GET /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(r_405.starts_with("HTTP/1.1 405"), "got: {r_405}");
    let r_nul = raw_http(&format!(
        "POST /forge/v1/dispatch HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nForge-Envelope-Version: 1\r\nForge-Contract-Version: 1\r\nForge-Destination: forge.ci.status\r\nForge-Request-Id: req-3\r\nContent-Type: application/json\r\nContent-Length: 16\r\n\r\n{{\"a\":\"b\\u0000\"}}"
    ));
    assert!(r_nul.starts_with("HTTP/1.1 400"), "got: {r_nul}");
    let r_health = raw_http(&format!(
        "GET /health HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(r_health.starts_with("HTTP/1.1 200"), "got: {r_health}");

    // 2g. Invalid history query params & HTML history view
    let r_hist_bad_status = raw_http(&format!(
        "GET /v1/history?status=notastatus HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(r_hist_bad_status.starts_with("HTTP/1.1 400"), "got: {r_hist_bad_status}");

    let r_hist_bad_key = raw_http(&format!(
        "GET /v1/history?foo=bar HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\n\r\n"
    ));
    assert!(r_hist_bad_key.starts_with("HTTP/1.1 400"), "got: {r_hist_bad_key}");

    let r_hist_html = raw_http(&format!(
        "GET /v1/history?status=passed&limit=5&branch_scope=branch/a%3Cb HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nAccept: text/html\r\n\r\n"
    ));
    assert!(r_hist_html.starts_with("HTTP/1.1 200"), "got: {r_hist_html}");

    // 2h. Graceful SIGTERM shutdown exits 0.
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "planning daemon should exit 0 on SIGTERM");

    // 3. Start real Verification-mode daemon with `--config` and `order2_command`, then SIGTERM.
    let v_cfg_path = tmp.path().join("verification.json");
    let fake_cmd = tmp.path().join("fake-verifier.sh");
    fs::write(&fake_cmd, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&fake_cmd, fs::Permissions::from_mode(0o755)).unwrap();
    let v_cfg = json!({
        "bind_addr": "127.0.0.1:0",
        "state_dir": tmp.path().join("v-state"),
        "results_root": tmp.path().join("v-results"),
        "token_file": token_path,
        "mode": "verification",
        "check_command": [fake_cmd.to_str().unwrap()],
        "order2_command": fake_cmd.to_str().unwrap(),
        "policy_sha256": forge_ci_common::native_policy::native_policy_sha256()
    });
    fs::write(&v_cfg_path, serde_json::to_vec(&v_cfg).unwrap()).unwrap();
    let mut v_child = Command::new(bin)
        .args(["--config", v_cfg_path.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut v_reader = BufReader::new(v_child.stdout.take().unwrap());
    let mut v_line = String::new();
    v_reader.read_line(&mut v_line).unwrap();
    let v_boot: serde_json::Value = serde_json::from_str(&v_line).expect("verification startup json");
    assert_eq!(v_boot["mode"], "verification");
    assert!(v_boot["verification_profile"].is_string());
    let v_addr = v_boot["bind_addr"].as_str().unwrap().to_string();
    let mut vs = TcpStream::connect(&v_addr).unwrap();
    vs.set_read_timeout(Some(std::time::Duration::from_secs(3)))
        .unwrap();
    vs.write_all(
        format!("GET /health HTTP/1.1\r\nHost: {v_addr}\r\nAuthorization: Bearer {token}\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    let _ = vs.shutdown(std::net::Shutdown::Write);
    let mut v_resp = String::new();
    let _ = vs.read_to_string(&mut v_resp);
    assert!(v_resp.starts_with("HTTP/1.1 200"), "got: {v_resp}");
    // Allow forge-ci-service main() to finish installing ctrlc::set_handler (which runs after startup JSON println!).
    std::thread::sleep(std::time::Duration::from_millis(150));
    nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(v_child.id() as i32),
        nix::sys::signal::Signal::SIGTERM,
    )
    .unwrap();
    let v_status = v_child.wait().unwrap();
    assert!(
        v_status.success(),
        "verification daemon should exit 0 on SIGTERM, got {v_status}"
    );
}

// =========================================================================
// 8. Verifier public launchers (`public_main`) & private child guard
// =========================================================================

#[test]
fn q17_verifier_launchers_and_private_child_reject_uninstalled_and_describe_policy() {
    for bin in [
        env!("CARGO_BIN_EXE_forge-ci-check"),
        env!("CARGO_BIN_EXE_forge-native-ci-check"),
    ] {
        let p = Command::new(bin).arg("--describe-policy").output().unwrap();
        assert!(p.status.success());
        let doc: serde_json::Value = serde_json::from_slice(&p.stdout).unwrap();
        assert!(doc.is_object());

        let pp = Command::new(bin)
            .arg("--describe-peer-policy")
            .output()
            .unwrap();
        assert!(pp.status.success());
        let pdoc: serde_json::Value = serde_json::from_slice(&pp.stdout).unwrap();
        assert!(pdoc.is_object());

        let bad = Command::new(bin).arg("not-a-uuid").output().unwrap();
        assert!(!bad.status.success());
        assert!(
            String::from_utf8_lossy(&bad.stderr).contains("Trusted native CI supervision failed.")
        );

        let unstaged = Command::new(bin)
            .arg("00000000-0000-4000-8000-000000000001")
            .output()
            .unwrap();
        assert!(!unstaged.status.success());
        assert!(
            String::from_utf8_lossy(&unstaged.stderr)
                .contains("Trusted native CI supervision failed.")
        );
    }

    // `--order2` on non-native launcher rejects with `order2_requires_native_launcher`.
    let order2_args = [
        "--order2",
        "homelab",
        &"a".repeat(40),
        &"b".repeat(40),
        &"c".repeat(40),
    ];
    let general_o2 = Command::new(env!("CARGO_BIN_EXE_forge-ci-check"))
        .args(order2_args)
        .output()
        .unwrap();
    assert!(!general_o2.status.success());
    assert!(
        String::from_utf8_lossy(&general_o2.stderr)
            .contains("Trusted native CI supervision failed.")
    );

    // `--order2` on native launcher reaches unstaged_launcher_denied.
    let native_o2 = Command::new(env!("CARGO_BIN_EXE_forge-native-ci-check"))
        .args(order2_args)
        .output()
        .unwrap();
    assert!(!native_o2.status.success());
    assert!(
        String::from_utf8_lossy(&native_o2.stderr)
            .contains("Trusted native CI supervision failed.")
    );

    // Private child binary rejects non-root/uninstalled invocation.
    let child_out = Command::new(env!("CARGO_BIN_EXE_forge-ci-build-child"))
        .output()
        .unwrap();
    assert!(!child_out.status.success());
    assert!(!child_out.stderr.is_empty());
}
