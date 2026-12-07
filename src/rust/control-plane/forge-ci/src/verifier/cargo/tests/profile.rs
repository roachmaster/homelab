//! Offline tests for `forge_ci::verifier` `cargo_profile` and `host` paths using `MemoryHostEnv`.

use crate::verifier::admission::{ActionRequest, Config, Launcher};
use crate::verifier::cargo_profile::compatibility;
use crate::verifier::host::VerificationHost;
use crate::verifier::host_env::memory::MemoryHostEnv;
use crate::verifier::source::SealedSource;
use crate::verifier::{ExecutionRequest, ExecutionResult};
use forge_core::io_client::IoClient;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

static NEXT: AtomicU64 = AtomicU64::new(1);

struct MockProc(Vec<u8>);
impl IoClient for MockProc {
    type Request = ExecutionRequest;
    type Response = ExecutionResult;
    type Error = String;
    fn execute(&self, _req: ExecutionRequest) -> Result<ExecutionResult, String> {
        Ok(ExecutionResult {
            code: 0,
            stdout: self.0.clone(),
            interrupted: false,
        })
    }
}

fn temp_dir(prefix: &str) -> PathBuf {
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("{prefix}-{}-{seq}", std::process::id()))
}

#[test]
fn offline_cargo_profile_and_verification_host_cover_non_root_and_validation() {
    let root = temp_dir("forge-civ");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let canon = root.canonicalize().unwrap();

    let env = MemoryHostEnv::new(&canon);
    let _ = env.execute(crate::verifier::host_env::HostEnvRequest::MonotonicMs);

    let cfg = Config {
        jenkins_instance: "ci-primary".into(),
        version: 1,
        result_version: 4,
        child_sha256: "a".repeat(64),
        verification_profile: forge_ci_common::native_policy::NATIVE_PROFILE.into(),
        verifier_sha256: "b".repeat(64),
        policy_sha256: "c".repeat(64),
        policy_path: canon.join("opt-forge-ci/policy.json"),
        projects: vec!["homelab".into()],
        build_user: "forge_ci".into(),
        submitter_user: "jenkins".into(),
        spool_root: canon.join("spool"),
        results_root: canon.join("results"),
        work_root: canon.join("work"),
        toolchain: canon.join("toolchain"),
        cargo_registry: canon.join("registry"),
        node_modules: canon.join("node_modules"),
        timeout_seconds: 60,
        require_main_ancestor: false,
        portal_artifact_export: false,
        cargo_cache: None,
    };

    assert!(Launcher::from_basename(&PathBuf::from("/usr/bin/forge-native-ci-check")).is_ok());
    assert!(Launcher::from_basename(&PathBuf::from("/usr/bin/forge-ci-check")).is_ok());
    assert!(Launcher::from_basename(&PathBuf::from("/usr/bin/other")).is_err());
    let _ = Launcher::Native.config_path();
    let _ = Launcher::General.config_path();

    let req = ActionRequest {
        version: 4,
        action_id: "11111111-1111-4111-8111-111111111111".into(),
        workflow_id: "22222222-2222-4222-8222-222222222222".into(),
        project_alias: "homelab".into(),
        candidate_commit: "d".repeat(40),
        candidate_tree: "e".repeat(40),
        expected_main: "f".repeat(40),
        gate_manifest_sha256: "0".repeat(64),
        bundle_sha256: "1".repeat(64),
        verification_profile: forge_ci_common::native_policy::NATIVE_PROFILE.into(),
        correlation_id: "33333333-3333-4333-8333-333333333333".into(),
        branch_scope: "main".into(),
    };
    let source = SealedSource {
        paths: vec!["README.md".into()],
        package_targets: canon.join("targets.json"),
        source: canon.clone(),
        target: canon.join("target"),
        environment: BTreeMap::new(),
    };
    assert!(compatibility(
        &cfg,
        &req,
        &source,
        &MockProc(b"rustc 1.97.1".to_vec()),
        Instant::now() + std::time::Duration::from_secs(5),
        Arc::new(AtomicBool::new(false)),
    )
    .is_err());

    let host = VerificationHost::with_env(cfg, MockProc(b"ok".to_vec()), env);
    let _ = host;

    let _ = std::fs::remove_dir_all(&root);
}
