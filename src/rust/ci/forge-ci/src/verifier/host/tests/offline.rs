//! Full offline tests for `VerificationHost::run`, `source::prepare`, pin/account
//! validation, phase failures, lock contention, cancellation, and `HostEnv` ports.

use super::super::lifecycle::VerificationHost;
use crate::verifier::filesystem::{canonical, digest};
use crate::verifier::host_env::memory::MemoryHostEnv;
use crate::verifier::host_env::{HostEnv, HostEnvRequest, HostEnvResponse};
use crate::verifier::process::{ChildSpec, ChildState, ChildStatus};
use crate::verifier::ProcessAuthority;
use crate::verifier::{Config, ExecutionRequest, ExecutionResult};
use forge_ci_common::native_policy::{
    native_gate_contract, native_phases_for_scope, native_policy_descriptor, native_policy_sha256,
    NATIVE_PROFILE,
};
use forge_core::io_client::IoClient;
use serde_json::{json, Value};
use std::fs::{self, Permissions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub(super) fn create_dir_all_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    let mut missing = Vec::new();
    let mut current = path;
    while !current.exists() {
        missing.push(current.to_path_buf());
        match current.parent() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    fs::create_dir_all(path)?;
    for dir in missing.into_iter().rev() {
        fs::set_permissions(&dir, Permissions::from_mode(mode))?;
    }
    Ok(())
}

pub(super) fn write_file_mode(path: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
    fs::write(path, data)?;
    fs::set_permissions(path, Permissions::from_mode(mode))
}

#[derive(Default)]
pub(super) struct ScriptedHostProcess {
    fail_phase_index: Option<usize>,
    dirty_tree: bool,
    tree_mismatch: bool,
    main_ancestor_fail: bool,
    child_setup_failed: Option<String>,
    cancel_on_phase: Option<usize>,
    low_coverage: bool,
    coverage_error: bool,
    calls: Arc<Mutex<Vec<Vec<String>>>>,
}

impl IoClient for ScriptedHostProcess {
    type Request = ExecutionRequest;
    type Response = ExecutionResult;
    type Error = String;

    fn execute(&self, mut req: Self::Request) -> Result<Self::Response, Self::Error> {
        self.calls.lock().unwrap().push(req.argv.clone());
        let cmd = req.argv.first().map(String::as_str).unwrap_or_default();
        if cmd == "/usr/bin/pkill" || cmd == "/usr/bin/pgrep" {
            return Ok(ExecutionResult {
                code: 1,
                stdout: Vec::new(),
                interrupted: false,
            });
        }
        if cmd == "/usr/bin/git" {
            if let Some(pos) = req.argv.iter().position(|a| a == "init") {
                let source = PathBuf::from(&req.argv[pos + 2]);
                create_dir_all_mode(
                    &source.join("src/rust/applications/forge-portal-web/tests/browser"),
                    0o755,
                )
                .map_err(|e| e.to_string())?;
                create_dir_all_mode(&source.join("src/rust/sub/src"), 0o755)
                    .map_err(|e| e.to_string())?;
                fs::write(source.join("src/rust/Cargo.toml"), b"[workspace]\n")
                    .map_err(|e| e.to_string())?;
                fs::write(source.join("src/rust/sub/Cargo.toml"), b"[package]\n")
                    .map_err(|e| e.to_string())?;
                fs::write(source.join("src/rust/sub/src/lib.rs"), b"pub fn ok() {}\n")
                    .map_err(|e| e.to_string())?;
                return Ok(ExecutionResult {
                    code: 0,
                    stdout: Vec::new(),
                    interrupted: false,
                });
            }
            if req.argv.iter().any(|a| a == "fetch" || a == "checkout") {
                return Ok(ExecutionResult {
                    code: 0,
                    stdout: Vec::new(),
                    interrupted: false,
                });
            }
            if req.argv.iter().any(|a| a == "rev-parse") {
                let tree = if self.tree_mismatch {
                    "9".repeat(40)
                } else {
                    "b".repeat(40)
                };
                return Ok(ExecutionResult {
                    code: 0,
                    stdout: format!("{tree}\n").into_bytes(),
                    interrupted: false,
                });
            }
            if req.argv.iter().any(|a| a == "ls-tree") {
                let blob_sha = "1".repeat(40);
                let out = format!(
                    "100644 blob {blob_sha} 12\tsrc/rust/Cargo.toml\0\
                     100644 blob {blob_sha} 15\tsrc/rust/sub/Cargo.toml\0\
                     100644 blob {blob_sha} 15\tsrc/rust/sub/src/lib.rs\0"
                );
                return Ok(ExecutionResult {
                    code: 0,
                    stdout: out.into_bytes(),
                    interrupted: false,
                });
            }
            if req.argv.iter().any(|a| a == "merge-base") {
                return Ok(ExecutionResult {
                    code: if self.main_ancestor_fail { 1 } else { 0 },
                    stdout: Vec::new(),
                    interrupted: false,
                });
            }
            if req.argv.iter().any(|a| a == "status") {
                return Ok(ExecutionResult {
                    code: 0,
                    stdout: if self.dirty_tree {
                        b" M src/rust/Cargo.toml\0".to_vec()
                    } else {
                        Vec::new()
                    },
                    interrupted: false,
                });
            }
        }
        if let ProcessAuthority::PrivateBuildHelper { .. } = &req.authority {
            let spec_path = PathBuf::from(&req.argv[1]);
            let spec: ChildSpec =
                serde_json::from_slice(&fs::read(&spec_path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            let index = spec_path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.strip_prefix("child-"))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(0);
            let status = ChildStatus {
                version: 1,
                supervisor_pid: spec.supervisor_pid,
                uid: spec.uid,
                gid: spec.gid,
                state: if self.child_setup_failed.is_some() {
                    ChildState::SetupFailed
                } else {
                    ChildState::Ready
                },
                reason: self.child_setup_failed.clone(),
            };
            let status_path = spec_path.with_extension("status.json");
            write_file_mode(
                &status_path,
                &serde_json::to_vec(&status).map_err(|e| e.to_string())?,
                0o644,
            )
            .map_err(|e| e.to_string())?;
            let fail = self.fail_phase_index == Some(index);
            if self.cancel_on_phase == Some(index) {
                req.cancellation.store(true, Ordering::SeqCst);
                return Ok(ExecutionResult {
                    code: 124,
                    stdout: Vec::new(),
                    interrupted: true,
                });
            }
            if let Some(log) = req.log.as_mut() {
                if fail {
                    let _ = writeln!(log, "test sample_failure ... FAILED");
                } else {
                    let _ = writeln!(log, "phase {index} ok");
                }
            }
            let mut stdout = Vec::new();
            if spec.argv.iter().any(|a| a == "llvm-cov") {
                let target_dir = PathBuf::from(&spec.env["CARGO_LLVM_COV_TARGET_DIR"]);
                if spec.argv.iter().any(|a| a == "--no-report") {
                    let bin_dir = target_dir.join("debug");
                    create_dir_all_mode(&bin_dir, 0o755).map_err(|e| e.to_string())?;
                    let bin = bin_dir.join("fake-test-bin");
                    if !bin.exists() {
                        write_file_mode(&bin, b"elf-or-macho", 0o755).map_err(|e| e.to_string())?;
                    }
                    if !spec
                        .env
                        .contains_key("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER")
                    {
                        write_file_mode(
                            &target_dir.join("forge-123-456_789.profraw"),
                            b"profraw",
                            0o644,
                        )
                        .map_err(|e| e.to_string())?;
                    }
                } else {
                    if self.coverage_error {
                        return Ok(ExecutionResult {
                            code: 1,
                            stdout: b"llvm-cov unavailable".to_vec(),
                            interrupted: false,
                        });
                    }
                    let manifest = spec.cwd.join(spec.argv.last().unwrap());
                    if manifest != spec.cwd.join("src/rust/Cargo.toml") {
                        return Ok(ExecutionResult {
                            code: 0,
                            interrupted: false,
                            stdout: peer_measurement::report(&spec)?,
                        });
                    }
                    let lib_rs = spec.cwd.join("src/rust/sub/src/lib.rs");
                    let covered = if self.low_coverage { 70_000 } else { 86_000 };
                    let pct = if self.low_coverage { 70.0 } else { 86.0 };
                    let lines = json!({"count": 100_000, "covered": covered, "percent": pct});
                    let report = json!({
                        "type": "llvm.coverage.json.export",
                        "cargo_llvm_cov": {
                            "version": "0.9.2",
                            "manifest_path": manifest.to_str().unwrap(),
                        },
                        "data": [{
                            "totals": { "lines": lines },
                            "files": [{ "filename": lib_rs.to_str().unwrap(), "summary": { "lines": lines } }],
                        }]
                    });
                    stdout = serde_json::to_vec(&report).unwrap();
                }
            }
            return Ok(ExecutionResult {
                code: if fail { 1 } else { 0 },
                stdout,
                interrupted: false,
            });
        }
        Err(format!("unexpected_process_request:{cmd}"))
    }
}

pub(super) struct TestSandbox {
    _guard: PathBuf,
    pub(super) root: PathBuf,
    pub(super) action: String,
    pub(super) env: MemoryHostEnv,
    pub(super) config: Config,
}

impl Drop for TestSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self._guard);
    }
}

fn setup_sandbox() -> TestSandbox {
    setup_sandbox_for_scope("branch/feature-agy")
}

pub(super) fn setup_sandbox_for_scope(scope: &str) -> TestSandbox {
    let base = fs::canonicalize(std::env::temp_dir()).expect("canonicalize temp_dir");
    let raw_root = base.join(format!("fci-host-test-{}", Uuid::new_v4()));
    create_dir_all_mode(&raw_root, 0o755).unwrap();
    let root = fs::canonicalize(&raw_root).unwrap();

    let mut env = MemoryHostEnv::new(&root);
    let verifier_bytes = b"fake-verifier-binary-v1";
    let child_bytes = b"fake-child-binary-v1";
    let verifier_sha = digest(verifier_bytes);
    let child_sha = digest(child_bytes);
    let verifier_dir = env
        .opt_root
        .join(format!("native-verifier-{}", &verifier_sha[..16]));
    create_dir_all_mode(&verifier_dir, 0o755).unwrap();
    create_dir_all_mode(&env.run_root, 0o700).unwrap();
    create_dir_all_mode(&env.tmp_root, 0o700).unwrap();
    let child_file = verifier_dir.join("forge-ci-build-child");
    write_file_mode(&child_file, child_bytes, 0o700).unwrap();

    write_file_mode(&env.verifier_exe, verifier_bytes, 0o700).unwrap();
    env.verifier_exe = fs::canonicalize(&env.verifier_exe).unwrap();

    let policy_raw = canonical(&native_policy_descriptor());
    let policy_file = verifier_dir.join("policy.json");
    write_file_mode(&policy_file, &policy_raw, 0o644).unwrap();

    let spool_root = root.join("spool");
    let results_root = root.join("results");
    let work_root = root.join("work");
    let toolchain = root.join("toolchain");
    let cargo_registry = root.join("registry");
    let node_modules = root.join("node_modules");
    for d in [
        &spool_root,
        &results_root,
        &work_root,
        &toolchain,
        &cargo_registry,
        &node_modules,
    ] {
        create_dir_all_mode(d, 0o755).unwrap();
    }
    let tc_bin = toolchain.join("bin");
    let tc_llvm = toolchain.join("lib/rustlib/x86_64-unknown-linux-gnu/bin");
    create_dir_all_mode(&tc_bin, 0o755).unwrap();
    create_dir_all_mode(&tc_llvm, 0o755).unwrap();
    for tool in [
        tc_bin.join("cargo-llvm-cov"),
        tc_bin.join("cargo"),
        tc_llvm.join("llvm-cov"),
        tc_llvm.join("llvm-profdata"),
    ] {
        write_file_mode(&tool, b"#!/bin/true\n", 0o755).unwrap();
    }

    let action = Uuid::new_v4().to_string();
    let request_dir = spool_root.join(&action);
    create_dir_all_mode(&request_dir, 0o755).unwrap();
    let bundle_bytes = b"fake-git-bundle-bytes";
    write_file_mode(&request_dir.join("candidate.bundle"), bundle_bytes, 0o644).unwrap();
    let request_json = canonical(&json!({
        "version": 4,
        "action_id": action,
        "workflow_id": Uuid::new_v4().to_string(),
        "project_alias": "homelab",
        "candidate_commit": "a".repeat(40),
        "candidate_tree": "b".repeat(40),
        "expected_main": "c".repeat(40),
        "gate_manifest_sha256": native_gate_contract(scope).unwrap(),
        "bundle_sha256": digest(bundle_bytes),
        "verification_profile": NATIVE_PROFILE,
        "correlation_id": Uuid::new_v4().to_string(),
        "branch_scope": scope,
    }));
    write_file_mode(&request_dir.join("request.json"), &request_json, 0o644).unwrap();

    let config = Config {
        jenkins_instance: "ci-primary".into(),
        version: 1,
        result_version: 4,
        child_sha256: child_sha,
        verification_profile: NATIVE_PROFILE.into(),
        verifier_sha256: verifier_sha.clone(),
        policy_sha256: native_policy_sha256(),
        policy_path: PathBuf::from(format!(
            "/opt/forge-ci/native-verifier-{}/policy.json",
            &verifier_sha[..16]
        )),
        projects: vec!["homelab".into()],
        build_user: "forge_ci".into(),
        submitter_user: "jenkins".into(),
        spool_root,
        results_root,
        work_root,
        toolchain,
        cargo_registry,
        node_modules,
        timeout_seconds: 120,
        require_main_ancestor: true,
        portal_artifact_export: false,
        cargo_cache: None,
    };

    TestSandbox {
        _guard: raw_root,
        root,
        action,
        env,
        config,
    }
}

#[test]
fn host_run_happy_path_replay_and_intent_mismatch_work_offline() {
    let sb = setup_sandbox();
    let process = ScriptedHostProcess::default();
    let host = VerificationHost::with_env(sb.config.clone(), process, sb.env.clone());
    let cancelled = Arc::new(AtomicBool::new(false));

    let receipt = host.run(&sb.action, cancelled.clone()).expect("happy path");
    assert_eq!(receipt["status"], "passed", "unexpected receipt: {receipt}");
    assert_eq!(receipt["cleanup_confirmed"], true);
    assert_eq!(receipt["failure"], Value::Null);
    let expected_checks = native_phases_for_scope("branch/feature-agy").unwrap().len();
    assert_eq!(receipt["checks"].as_array().unwrap().len(), expected_checks);
    assert!(!sb.config.work_root.join("active").exists());
    assert!(!sb.env.chown_log.lock().unwrap().is_empty());

    // Exact replay returns persisted durable receipt without re-running phases.
    let replayed = host.run(&sb.action, cancelled.clone()).expect("replay");
    assert_eq!(replayed, receipt);

    // Mutated intent for same action ID rejects replay cleanly.
    let req_path = sb.config.spool_root.join(&sb.action).join("request.json");
    let mut modified: Value = serde_json::from_slice(&fs::read(&req_path).unwrap()).unwrap();
    modified["candidate_commit"] = json!("d".repeat(40));
    fs::write(&req_path, canonical(&modified)).unwrap();
    let err = host.run(&sb.action, cancelled).unwrap_err();
    assert_eq!(err, "replay_intent_changed");
}

#[test]
fn host_run_validates_pins_accounts_and_bundle_offline() {
    let mut sb = setup_sandbox();
    let cancel = || Arc::new(AtomicBool::new(false));

    // Non-root caller rejected immediately.
    sb.env.root_caller = false;
    let host = VerificationHost::with_env(
        sb.config.clone(),
        ScriptedHostProcess::default(),
        sb.env.clone(),
    );
    assert_eq!(
        host.run(&sb.action, cancel()).unwrap_err(),
        "privileged_action_denied"
    );
    sb.env.root_caller = true;

    // Non-canonical UUID rejected.
    let host = VerificationHost::with_env(
        sb.config.clone(),
        ScriptedHostProcess::default(),
        sb.env.clone(),
    );
    assert_eq!(
        host.run("not-a-uuid", cancel()).unwrap_err(),
        "privileged_action_denied"
    );

    // Account isolation enforcement.
    sb.env.accounts.build_group_name = "wheel".into();
    let host = VerificationHost::with_env(
        sb.config.clone(),
        ScriptedHostProcess::default(),
        sb.env.clone(),
    );
    assert_eq!(
        host.run(&sb.action, cancel()).unwrap_err(),
        "nonisolated_build_account"
    );
    sb.env.accounts.build_group_name = "forge_ci".into();

    // Verifier digest mismatch.
    let mut bad_cfg = sb.config.clone();
    bad_cfg.child_sha256 = "0".repeat(64);
    let host = VerificationHost::with_env(bad_cfg, ScriptedHostProcess::default(), sb.env.clone());
    assert_eq!(
        host.run(&sb.action, cancel()).unwrap_err(),
        "child_digest_mismatch"
    );

    // Policy pin mismatch.
    let mut bad_policy = sb.config.clone();
    bad_policy.policy_sha256 = "f".repeat(64);
    let host =
        VerificationHost::with_env(bad_policy, ScriptedHostProcess::default(), sb.env.clone());
    assert_eq!(
        host.run(&sb.action, cancel()).unwrap_err(),
        "native_policy_pin_mismatch"
    );

    // Child mode 0o755 rejected.
    let child_path = sb
        .env
        .resolve_opt_path(&sb.config.child_path().unwrap())
        .unwrap();
    fs::set_permissions(&child_path, Permissions::from_mode(0o755)).unwrap();
    let host = VerificationHost::with_env(
        sb.config.clone(),
        ScriptedHostProcess::default(),
        sb.env.clone(),
    );
    assert_eq!(
        host.run(&sb.action, cancel()).unwrap_err(),
        "private_child_mode_invalid"
    );
    fs::set_permissions(&child_path, Permissions::from_mode(0o700)).unwrap();

    // Tampered candidate bundle rejected before locking/execution.
    fs::write(
        sb.config
            .spool_root
            .join(&sb.action)
            .join("candidate.bundle"),
        b"tampered-bundle",
    )
    .unwrap();
    assert_eq!(
        host.run(&sb.action, cancel()).unwrap_err(),
        "candidate_bundle_changed"
    );
}

#[test]
fn host_run_short_circuits_failing_phase_and_records_prepare_or_lock_errors() {
    // 1. Failing phase short-circuits remaining stages, records failure + cleanup receipt.
    let sb1 = setup_sandbox();
    let proc1 = ScriptedHostProcess {
        fail_phase_index: Some(0),
        ..Default::default()
    };
    let host1 = VerificationHost::with_env(sb1.config.clone(), proc1, sb1.env.clone());
    let res1 = host1
        .run(&sb1.action, Arc::new(AtomicBool::new(false)))
        .expect("failing check still yields signed receipt");
    assert_eq!(res1["status"], "failed");
    assert_eq!(res1["failure"], "checks_failed");
    assert_eq!(res1["cleanup_confirmed"], true);
    let stages1 = res1["stages"].as_array().unwrap();
    assert!(stages1.iter().any(|s| s["status"] == "not_run"));

    // 2. Source prepare classification: tree mismatch & missing main ancestor.
    let sb2 = setup_sandbox();
    let proc2 = ScriptedHostProcess {
        tree_mismatch: true,
        ..Default::default()
    };
    let res2 = VerificationHost::with_env(sb2.config.clone(), proc2, sb2.env.clone())
        .run(&sb2.action, Arc::new(AtomicBool::new(false)))
        .expect("prepare failure writes receipt");
    assert_eq!(res2["status"], "failed");
    assert_eq!(res2["failure"], "checkout_failed");

    let sb3 = setup_sandbox();
    let proc3 = ScriptedHostProcess {
        main_ancestor_fail: true,
        ..Default::default()
    };
    let res3 = VerificationHost::with_env(sb3.config.clone(), proc3, sb3.env.clone())
        .run(&sb3.action, Arc::new(AtomicBool::new(false)))
        .expect("ancestor failure writes receipt");
    assert_eq!(res3["failure"], "main_ancestor_required");

    // 3. Scripted lock error + cancelled marker file.
    let mut sb4 = setup_sandbox();
    sb4.env.scripted_lock_error = Some("executor_lock_cancelled_or_timed_out".into());
    let lock_err = VerificationHost::with_env(
        sb4.config.clone(),
        ScriptedHostProcess::default(),
        sb4.env.clone(),
    )
    .run(&sb4.action, Arc::new(AtomicBool::new(false)))
    .unwrap_err();
    assert_eq!(lock_err, "executor_lock_cancelled_or_timed_out");

    sb4.env.scripted_lock_error = None;
    write_file_mode(
        &sb4.config.spool_root.join(&sb4.action).join("cancelled"),
        b"1",
        0o644,
    )
    .unwrap();
    let cancel_lock_err = VerificationHost::with_env(
        sb4.config.clone(),
        ScriptedHostProcess::default(),
        sb4.env.clone(),
    )
    .run(&sb4.action, Arc::new(AtomicBool::new(false)))
    .unwrap_err();
    assert_eq!(cancel_lock_err, "executor_lock_cancelled_or_timed_out");

    // Mid-run cancellation writes failed receipt with cancelled_or_timed_out.
    let sb5 = setup_sandbox();
    let proc5 = ScriptedHostProcess {
        cancel_on_phase: Some(0),
        ..Default::default()
    };
    let res5 = VerificationHost::with_env(sb5.config.clone(), proc5, sb5.env.clone())
        .run(&sb5.action, Arc::new(AtomicBool::new(false)))
        .expect("mid-run cancellation persists cancelled receipt");
    assert_eq!(res5["status"], "failed");
    assert_eq!(res5["failure"], "cancelled_or_timed_out");
}

#[test]
fn host_run_handles_dirty_tree_setup_failure_and_env_ioclient_contract() {
    let sb = setup_sandbox();
    assert!(matches!(
        sb.env.execute(HostEnvRequest::MonotonicMs),
        Ok(HostEnvResponse::Milliseconds(10_025))
    ));
    assert!(matches!(
        sb.env.execute(HostEnvRequest::CurrentExe),
        Ok(HostEnvResponse::Path(p)) if p == sb.env.verifier_exe
    ));

    // Dirty git status after build checks turns outcome into failure.
    let proc_dirty = ScriptedHostProcess {
        dirty_tree: true,
        ..Default::default()
    };
    let dirty_receipt = VerificationHost::with_env(sb.config.clone(), proc_dirty, sb.env.clone())
        .run(&sb.action, Arc::new(AtomicBool::new(false)))
        .expect("dirty tree writes failed receipt");
    assert_eq!(dirty_receipt["status"], "failed");
    assert_eq!(dirty_receipt["failure"], "source_changed_during_checks");

    // Setup failure from ChildStatus short-circuits cleanly.
    let sb2 = setup_sandbox();
    let proc_setup = ScriptedHostProcess {
        child_setup_failed: Some("uid_drop_failed".into()),
        ..Default::default()
    };
    let setup_receipt = VerificationHost::with_env(sb2.config.clone(), proc_setup, sb2.env.clone())
        .run(&sb2.action, Arc::new(AtomicBool::new(false)))
        .expect("setup failure writes unavailable receipt");
    assert_eq!(setup_receipt["status"], "failed");
    assert_eq!(setup_receipt["failure"], "verification_unavailable");
    assert!(sb2.root.exists());
}

#[test]
fn host_run_covers_pins_accounts_replay_main_export_coverage_and_cache_fallback() {
    // 1. Validate pin mismatches & account isolation checks.
    for (mutate, expected_err) in [
        (0u8, "verifier_digest_mismatch"),
        (1u8, "child_digest_mismatch"),
        (2u8, "native_policy_pin_mismatch"),
        (3u8, "nonisolated_build_account"),
        (4u8, "nonisolated_build_account"),
    ] {
        let mut sb = setup_sandbox();
        match mutate {
            0 => fs::write(&sb.env.verifier_exe, b"tampered-verifier").unwrap(),
            1 => sb.config.child_sha256 = "f".repeat(64),
            2 => sb.config.policy_sha256 = "f".repeat(64),
            3 => sb.env.accounts.build_uid = 0,
            _ => sb.env.accounts.build_group_name = "other".into(),
        }
        let err = VerificationHost::with_env(
            sb.config.clone(),
            ScriptedHostProcess::default(),
            sb.env.clone(),
        )
        .run(&sb.action, Arc::new(AtomicBool::new(false)))
        .unwrap_err();
        assert_eq!(err, expected_err);
    }

    // 2. Existing result replay match, intent mismatch, and cache replay unavailable.
    let mut sb_replay = setup_sandbox();
    let initial = VerificationHost::with_env(
        sb_replay.config.clone(),
        ScriptedHostProcess::default(),
        sb_replay.env.clone(),
    )
    .run(&sb_replay.action, Arc::new(AtomicBool::new(false)))
    .unwrap();
    let replayed = VerificationHost::with_env(
        sb_replay.config.clone(),
        ScriptedHostProcess::default(),
        sb_replay.env.clone(),
    )
    .run(&sb_replay.action, Arc::new(AtomicBool::new(false)))
    .unwrap();
    assert_eq!(replayed["action_id"], initial["action_id"]);

    let req_path = sb_replay
        .config
        .spool_root
        .join(&sb_replay.action)
        .join("request.json");
    let mut modified_req: Value = serde_json::from_slice(&fs::read(&req_path).unwrap()).unwrap();
    modified_req["candidate_commit"] = json!("d".repeat(40));
    fs::write(&req_path, canonical(&modified_req)).unwrap();
    let intent_err = VerificationHost::with_env(
        sb_replay.config.clone(),
        ScriptedHostProcess::default(),
        sb_replay.env.clone(),
    )
    .run(&sb_replay.action, Arc::new(AtomicBool::new(false)))
    .unwrap_err();
    assert_eq!(intent_err, "replay_intent_changed");

    sb_replay.config.cargo_cache = Some(json!({
        "enabled": true,
        "root": format!("/mnt/data/forge-homelab/missing-{}", sb_replay.action)
    }));
    let cache_replay_err = VerificationHost::with_env(
        sb_replay.config.clone(),
        ScriptedHostProcess::default(),
        sb_replay.env.clone(),
    )
    .run(&sb_replay.action, Arc::new(AtomicBool::new(false)))
    .unwrap_err();
    assert!(cache_replay_err.starts_with("cache_replay_recovery_unavailable:"));

    // 3. Enabled cargo_cache falls back cleanly when cache lease cannot open as owner 0.
    let mut sb_cache = setup_sandbox();
    sb_cache.config.cargo_cache = Some(json!({
        "enabled": true,
        "root": format!("/mnt/data/forge-homelab/missing-{}", sb_cache.action)
    }));
    let cache_res = VerificationHost::with_env(
        sb_cache.config.clone(),
        ScriptedHostProcess::default(),
        sb_cache.env.clone(),
    )
    .run(&sb_cache.action, Arc::new(AtomicBool::new(false)))
    .unwrap();
    assert_eq!(cache_res["status"], "passed");
    assert_eq!(cache_res["cache"]["restore_status"], "unavailable");

    // 4. Main branch scope requires portal_artifact_export=true.
    let sb_main = setup_sandbox();
    let mut main_req: Value = serde_json::from_slice(
        &fs::read(
            sb_main
                .config
                .spool_root
                .join(&sb_main.action)
                .join("request.json"),
        )
        .unwrap(),
    )
    .unwrap();
    main_req["branch_scope"] = json!("main");
    main_req["expected_main"] = main_req["candidate_commit"].clone();
    main_req["gate_manifest_sha256"] = json!(native_gate_contract("main").unwrap());
    fs::write(
        sb_main
            .config
            .spool_root
            .join(&sb_main.action)
            .join("request.json"),
        canonical(&main_req),
    )
    .unwrap();
    let main_err = VerificationHost::with_env(
        sb_main.config.clone(),
        ScriptedHostProcess::default(),
        sb_main.env.clone(),
    )
    .run(&sb_main.action, Arc::new(AtomicBool::new(false)))
    .unwrap_err();
    assert_eq!(main_err, "portal_artifact_export_required_on_main");

    // 5. Workspace line coverage threshold unmet & coverage measurement unavailable.
    let sb_low = setup_sandbox();
    let low_res = VerificationHost::with_env(
        sb_low.config.clone(),
        ScriptedHostProcess {
            low_coverage: true,
            ..Default::default()
        },
        sb_low.env.clone(),
    )
    .run(&sb_low.action, Arc::new(AtomicBool::new(false)))
    .unwrap();
    assert_eq!(
        low_res["failure"],
        "workspace_line_coverage_threshold_unmet"
    );

    let sb_cov_err = setup_sandbox();
    let cov_err_res = VerificationHost::with_env(
        sb_cov_err.config.clone(),
        ScriptedHostProcess {
            coverage_error: true,
            ..Default::default()
        },
        sb_cov_err.env.clone(),
    )
    .run(&sb_cov_err.action, Arc::new(AtomicBool::new(false)))
    .unwrap();
    assert_eq!(cov_err_res["failure"], "verification_unavailable");

    // 6. Closed child setup error codes map cleanly onto check stage reasons.
    for reason in [
        "private_child_setup_failed",
        "no_new_privileges_failed",
        "capabilities_not_cleared",
        "identity_drop_unproven",
        "parent_death_guard_failed",
        "supervisor_disappeared",
        "private_child_exec_failed",
        "private_child_identity_mismatch",
        "child_digest_mismatch",
        "process_output_limit",
    ] {
        let sb_err = setup_sandbox();
        let res = VerificationHost::with_env(
            sb_err.config.clone(),
            ScriptedHostProcess {
                child_setup_failed: Some(reason.to_string()),
                ..Default::default()
            },
            sb_err.env.clone(),
        )
        .run(&sb_err.action, Arc::new(AtomicBool::new(false)))
        .unwrap();
        assert_eq!(res["status"], "failed");
        assert_eq!(res["failure"], "verification_unavailable");
    }

    // 7. Main branch with portal_artifact_export=true enters release_inputs::build
    //    and records failure when role build fails or succeeds through capture.
    let mut sb_main_exp = setup_sandbox();
    sb_main_exp.config.portal_artifact_export = true;
    let main_req_path = sb_main_exp
        .config
        .spool_root
        .join(&sb_main_exp.action)
        .join("request.json");
    let mut main_exp_req: Value =
        serde_json::from_slice(&fs::read(&main_req_path).unwrap()).unwrap();
    main_exp_req["branch_scope"] = json!("main");
    main_exp_req["expected_main"] = main_exp_req["candidate_commit"].clone();
    main_exp_req["gate_manifest_sha256"] = json!(native_gate_contract("main").unwrap());
    fs::write(&main_req_path, canonical(&main_exp_req)).unwrap();
    let main_exp_res = VerificationHost::with_env(
        sb_main_exp.config.clone(),
        ScriptedHostProcess::default(),
        sb_main_exp.env.clone(),
    )
    .run(&sb_main_exp.action, Arc::new(AtomicBool::new(false)))
    .unwrap();
    // Scripted process does not emit real portal assets so capture fails cleanly without panicking.
    assert_eq!(main_exp_res["status"], "failed");
    assert!(main_exp_res["failure"].is_string());
}

#[path = "peer_measurement.rs"]
mod peer_measurement;

pub(crate) fn order2_fixture_receipt(
    candidate: forge_ci_common::order2::Candidate,
    exit: i32,
) -> (i32, Vec<u8>) {
    use crate::verifier::order2;

    let sb = setup_sandbox_for_scope(order2::SCOPE);
    let original = sb.config.spool_root.join(&sb.action);
    let path = original.join("request.json");
    let mut request: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let action = order2::action_id(&candidate);
    assert_eq!(action, "10214fa8-f0c0-8169-b2d6-6805bcbc4ed2");
    request["action_id"] = json!(action);
    write_file_mode(&path, &canonical(&request), 0o644).unwrap();
    let request_dir = sb.config.spool_root.join(&action);
    fs::rename(original, &request_dir).unwrap();
    let process = ScriptedHostProcess {
        fail_phase_index: (exit == 1).then_some(0),
        tree_mismatch: exit == order2::ERROR_EXIT,
        ..Default::default()
    };
    let calls = Arc::clone(&process.calls);
    let host = VerificationHost::with_env(sb.config.clone(), process, sb.env.clone());
    let cancellation = Arc::new(AtomicBool::new(false));

    let mut wrong_packet = request.clone();
    wrong_packet["candidate_tree"] = json!("d".repeat(40));
    let path = request_dir.join("request.json");
    write_file_mode(&path, &canonical(&wrong_packet), 0o644).unwrap();
    assert_eq!(
        host.run_order2(&candidate, cancellation.clone())
            .unwrap_err(),
        "order2_request_identity_mismatch"
    );
    assert!(calls.lock().unwrap().is_empty());
    write_file_mode(&path, &canonical(&request), 0o644).unwrap();

    let result = host.run_order2(&candidate, cancellation.clone()).unwrap();
    let calls_after_run = calls.lock().unwrap().len();
    assert_eq!(host.run_order2(&candidate, cancellation).unwrap(), result);
    assert_eq!(calls.lock().unwrap().len(), calls_after_run);
    let mut output = Vec::new();
    let code = order2::write_receipt(candidate, &result, &mut output).unwrap_or(order2::ERROR_EXIT);
    assert_eq!(code, exit);
    if code == 1 {
        assert_eq!(
            result["log_sha256"],
            digest(&fs::read(sb.config.results_root.join(format!("{action}.log"))).unwrap())
        );
    }
    (code, output)
}
