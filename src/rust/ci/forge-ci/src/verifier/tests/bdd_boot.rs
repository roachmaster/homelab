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

mod q17_slice4_verifier_doubles {
    use forge_ci::verifier::boot::memory::{
        register as register_memory, MemoryProcess, MemorySeed, MemoryStageEmitter,
        MemoryVerifierFs,
    };
    use forge_ci::verifier::boot::{StageEmitRequest, VerifierFsRequest, VerifierFsResponse};
    use forge_ci::verifier::host_env::memory::MemoryHostEnv;
    use forge_ci::verifier::{
        ExecutionRequest, ExecutionResult, HostEnv, HostEnvRequest, HostEnvResponse,
        ProcessAuthority, StageRequest,
    };
    use forge_ci_common::events::{JenkinsEventEmit, JenkinsEventEmitParams};
    use forge_core::bootstrap::Registry;
    use forge_core::io_client::IoClient;
    use forge_core::provider::Factory;
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn verifier_boot_memory_doubles_register_freeze_and_record_all_operations() {
        let seed = MemorySeed {
            process: MemoryProcess::ok(0, b"ok-out"),
            stage: MemoryStageEmitter::new(),
            fs: MemoryVerifierFs::new(),
        };
        let frozen = Registry::new()
            .register(register_memory(seed).expect("register memory"))
            .expect("group")
            .freeze()
            .expect("freeze");
        let ((), factories) = frozen.into_factories();

        let proc = factories.process.create().expect("process");
        assert_eq!(proc.call_count(), 0);
        let res: ExecutionResult = proc
            .execute(ExecutionRequest {
                argv: vec!["/usr/bin/true".into()],
                cwd: None,
                env: BTreeMap::new(),
                deadline: Instant::now() + Duration::from_secs(5),
                max_output: 4096,
                cancellation: Arc::new(AtomicBool::new(false)),
                cancellation_file: None,
                log: None,
                authority: ProcessAuthority::TrustedObservation,
            })
            .expect("exec");
        assert_eq!(res.code, 0);
        assert_eq!(res.stdout, b"ok-out");
        assert_eq!(proc.call_count(), 1);

        let stage = factories.stage.create().expect("stage");
        assert!(stage.events().is_empty());
        let emit_req = StageEmitRequest {
            stage_id: "unit-tests".into(),
            status: "passed".into(),
            detail: "clean".into(),
        };
        let emit_resp = stage.execute(emit_req.clone()).expect("emit");
        assert!(emit_resp.accepted);
        assert_eq!(stage.events(), vec![emit_req]);

        let fs = factories.fs.create().expect("fs");
        let p = PathBuf::from("/mem/receipt.json");
        assert_eq!(
            fs.execute(VerifierFsRequest::Exists(p.clone())).unwrap(),
            VerifierFsResponse::Exists(false)
        );
        assert!(fs.execute(VerifierFsRequest::ReadBytes(p.clone())).is_err());
        assert_eq!(
            fs.execute(VerifierFsRequest::WriteBytes {
                path: p.clone(),
                bytes: b"{}".to_vec(),
            })
            .unwrap(),
            VerifierFsResponse::Written
        );
        assert_eq!(
            fs.execute(VerifierFsRequest::Exists(p.clone())).unwrap(),
            VerifierFsResponse::Exists(true)
        );
        assert_eq!(
            fs.execute(VerifierFsRequest::ReadBytes(p)).unwrap(),
            VerifierFsResponse::Bytes(b"{}".to_vec())
        );
    }

    #[test]
    fn memory_host_env_covers_error_injections_and_recording() {
        let tmp = std::env::temp_dir().join(format!("q17-s4-memenv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let canon = tmp.canonicalize().unwrap_or(tmp.clone());

        let mut env = MemoryHostEnv::new(&canon);
        assert_eq!(env.opt_base_dir(), canon.join("opt-forge-ci").as_path());
        assert_eq!(env.tmp_root(), canon.join("tmp").as_path());
        assert!(env.ensure_root_caller().is_ok());

        env.root_caller = false;
        assert_eq!(
            env.ensure_root_caller().unwrap_err(),
            "privileged_action_denied"
        );
        env.root_caller = true;

        let accts = env.resolve_accounts("forge_ci", "jenkins").unwrap();
        assert_eq!(accts.build_group_name, "forge_ci");
        assert_eq!(env.current_exe().unwrap(), env.verifier_exe);
        assert!(env.monotonic_ms().unwrap() >= 10_000);
        assert_eq!(
            env.resolve_opt_path(Path::new("/opt/forge-ci/x")).unwrap(),
            canon.join("opt-forge-ci/x")
        );
        assert_eq!(
            env.resolve_opt_path(Path::new("/etc/passwd")).unwrap(),
            PathBuf::from("/etc/passwd")
        );

        assert!(env.chown(Path::new("/tmp/a"), 1001, 1001, "ctx").is_ok());
        assert_eq!(env.chown_log.lock().unwrap().len(), 1);
        env.scripted_chown_error = Some("chown_denied".into());
        assert_eq!(
            env.chown(Path::new("/tmp/b"), 1001, 1001, "ctx").unwrap_err(),
            "chown_denied"
        );
        env.scripted_chown_error = None;

        let mk_stage = || {
            let event = JenkinsEventEmit::create(JenkinsEventEmitParams {
                project_alias: "homelab".into(),
                jenkins_instance: "mc-native".into(),
                job_name: "homelab".into(),
                delivery_id: "deliv-1".into(),
                event_kind: "stage_started".into(),
                occurred_at: "2026-06-15T12:00:00Z".into(),
                summary: "start".into(),
                build_number: Some(1),
                stage_name: Some("unit".into()),
                ..Default::default()
            })
            .unwrap();
            StageRequest {
                event,
                request_id: "req-stage-1".into(),
                deadline: Instant::now() + Duration::from_secs(5),
            }
        };
        assert!(env.emit_stage(mk_stage()).is_ok());
        assert_eq!(env.stage_log.lock().unwrap().len(), 1);
        env.scripted_stage_error = Some("stage_down".into());
        assert_eq!(env.emit_stage(mk_stage()).unwrap_err(), "stage_down");

        assert!(env.execute(HostEnvRequest::FixedUidLockPath).is_err());
        std::fs::create_dir_all(&env.run_root).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&env.run_root, std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        assert!(matches!(
            env.execute(HostEnvRequest::FixedUidLockPath).unwrap(),
            HostEnvResponse::Path(_)
        ));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
