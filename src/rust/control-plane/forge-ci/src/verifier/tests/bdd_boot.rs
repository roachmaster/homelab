use forge_ci::verifier::boot::memory::{MemoryProcess, MemoryStageEmitter, MemoryVerifierFs};
use forge_ci::verifier::boot::{
    register, register_with, BootError, Config, StageEmitRequest, VerifierFsRequest,
    VerifierFsResponse,
};
use forge_ci::verifier::{Config as VerifierConfig, ExecutionRequest, ProcessAuthority};
use forge_core::bootstrap::Registry;
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use forge_scene::bdd::{ensure, verify, Steps};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};

const FEATURE: &str =
    include_str!("../../../../../authoring/forge-scene/features/forge_ci_verifier_boot.feature");

fn sample_config(work_root: PathBuf) -> Config {
    let digest = "b".repeat(64);
    Config::new(VerifierConfig {
        jenkins_instance: "ci-primary".into(),
        version: 1,
        result_version: 4,
        child_sha256: digest.clone(),
        verification_profile: forge_ci_common::native_policy::NATIVE_PROFILE.into(),
        verifier_sha256: digest.clone(),
        policy_sha256: digest.clone(),
        policy_path: PathBuf::from(format!(
            "/opt/forge-ci/native-verifier-{}/policy.json",
            &digest[..16]
        )),
        projects: vec!["homelab".into()],
        build_user: "forge_ci".into(),
        submitter_user: "jenkins".into(),
        spool_root: PathBuf::from("/var/spool/forge-ci"),
        results_root: PathBuf::from("/var/lib/forge-ci/results"),
        work_root,
        toolchain: PathBuf::from("/opt/rust"),
        cargo_registry: PathBuf::from("/var/cache/cargo"),
        node_modules: PathBuf::from("/opt/node_modules"),
        timeout_seconds: 600,
        require_main_ancestor: true,
        portal_artifact_export: false,
        cargo_cache: None,
    })
}

#[derive(Default)]
struct World {
    register_ok: bool,
    construction_failed: bool,
    all_ok: bool,
}

fn steps() -> Steps<World> {
    Steps::new()
        .given(
            "the CI verifier boot module can validate paths without touching disk",
            |_: &mut World, _| Ok(()),
        )
        .given(
            "the CI verifier boot module can wire process, stage, and filesystem doubles",
            |_, _| Ok(()),
        )
        .when("the verifier is staged with a nonexistent work root", |w, _| {
            let group = register(sample_config(PathBuf::from(
                "/nonexistent/ci-verifier-bdd-work",
            )))
            .map_err(|e| e.to_string())?;
            w.register_ok = true;
            let frozen = Registry::new()
                .register(group)
                .map_err(|e| e.to_string())?
                .freeze()
                .map_err(|e| e.to_string())?;
            let ((), f) = frozen.into_factories();
            w.construction_failed = matches!(f.fs.create(), Err(BootError::Construction(_)));
            Ok(())
        })
        .when(
            "the verifier is registered with memory doubles and runs a process, stage, and file check",
            |w, _| {
                let frozen = Registry::new()
                    .register(
                        register_with(
                            sample_config(PathBuf::from("/var/lib/forge-ci/work")),
                            MemoryProcess::ok(0, b"ok"),
                            MemoryStageEmitter::new(),
                            MemoryVerifierFs::new(),
                        )
                        .map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?
                    .freeze()
                    .map_err(|e| e.to_string())?;
                let ((), f) = frozen.into_factories();
                let proc_p = Singleton::new(f.process.create().map_err(|e| e.to_string())?);
                let out = proc_p
                    .acquire()
                    .unwrap()
                    .execute(ExecutionRequest {
                        argv: vec!["/bin/true".into()],
                        cwd: None,
                        env: BTreeMap::new(),
                        deadline: Instant::now() + Duration::from_secs(5),
                        max_output: 1024,
                        cancellation: Arc::new(AtomicBool::new(false)),
                        cancellation_file: None,
                        log: None,
                        authority: ProcessAuthority::TrustedObservation,
                    })?;
                let st_p = Transient::new(f.stage);
                let st = st_p
                    .acquire()
                    .map_err(|e| e.to_string())?
                    .execute(StageEmitRequest {
                        stage_id: "lint".into(),
                        status: "passed".into(),
                        detail: "clean".into(),
                    })
                    .map_err(|e| e.to_string())?;
                let fs_p = Singleton::new(f.fs.create().map_err(|e| e.to_string())?);
                let p = PathBuf::from("/var/lib/forge-ci/work/ok.json");
                fs_p.acquire()
                    .unwrap()
                    .execute(VerifierFsRequest::WriteBytes {
                        path: p.clone(),
                        bytes: b"1".to_vec(),
                    })
                    .map_err(|e| e.to_string())?;
                let exists = fs_p
                    .acquire()
                    .unwrap()
                    .execute(VerifierFsRequest::Exists(p))
                    .map_err(|e| e.to_string())?;
                w.all_ok = out.code == 0 && st.accepted && exists == VerifierFsResponse::Exists(true);
                Ok(())
            },
        )
        .then(
            "staging succeeds while filesystem factory creation reports a construction error",
            |w, _| {
                ensure(w.register_ok, "register failed")?;
                ensure(w.construction_failed, "expected BootError::Construction")
            },
        )
        .then(
            "all three doubles return the expected in-memory outcomes",
            |w, _| ensure(w.all_ok, "one or more doubles failed"),
        )
}

#[test]
fn forge_ci_verifier_boot_feature() {
    let report = verify(FEATURE, &steps())
        .unwrap_or_else(|errors| panic!("forge_ci_verifier_boot.feature failed:\n{errors}"));
    assert_eq!(report.scenarios, 2);
}
