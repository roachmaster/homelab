//! Boot registry and factory conformance tests for `forge_ci::verifier`.

use crate::verifier::boot::memory::{
    MemoryProcess, MemorySeed, MemoryStageEmitter, MemoryVerifierFs,
};
use crate::verifier::boot::*;
use crate::verifier::Config as VerifierConfig;
use crate::verifier::{ExecutionRequest, ProcessAuthority};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};

fn sample_config(work_root: PathBuf) -> Config {
    let digest = "a".repeat(64);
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

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let mut bad = sample_config(PathBuf::from("/var/lib/forge-ci/work"));
    bad.verifier.timeout_seconds = 0;
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = sample_config(PathBuf::from("/nonexistent/forge-ci-verifier-work"));
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let cfg = sample_config(PathBuf::from("/var/lib/forge-ci/work"));
    let reg = Registry::new()
        .register(register(cfg.clone()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(cfg).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.ci_verifier.conflict", &[PROCESS_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: PROCESS_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 1);
}

// Conformance Test 3: downstream consumer requiring verifier bindings fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.ci_verifier.test_consumer",
            &["forge.ci_verifier.test_consumer.out"],
            &[PROCESS_BINDING, HOST_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing verifier bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register(sample_config(PathBuf::from("/var/lib/forge-ci/work"))).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered verifier group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let process = MemoryProcess::ok(0, b"verified");
    let stage = MemoryStageEmitter::new();
    let fs = MemoryVerifierFs::new();

    let cfg = sample_config(PathBuf::from("/var/lib/forge-ci/work"));
    let frozen = Registry::new()
        .register(register_with(cfg, process, stage, fs).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let proc_prov = Singleton::new(f.process.create().unwrap());
    let res = proc_prov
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
        })
        .unwrap();
    assert_eq!(res.code, 0);
    assert_eq!(res.stdout, b"verified");

    let stage_prov = Transient::new(f.stage);
    let stage_res = stage_prov
        .acquire()
        .unwrap()
        .execute(StageEmitRequest {
            stage_id: "check".into(),
            status: "passed".into(),
            detail: "ok".into(),
        })
        .unwrap();
    assert!(stage_res.accepted);

    let fs_prov = Singleton::new(f.fs.create().unwrap());
    let path = PathBuf::from("/var/lib/forge-ci/work/receipt.json");
    fs_prov
        .acquire()
        .unwrap()
        .execute(VerifierFsRequest::WriteBytes {
            path: path.clone(),
            bytes: b"{}".to_vec(),
        })
        .unwrap();
    assert_eq!(
        fs_prov
            .acquire()
            .unwrap()
            .execute(VerifierFsRequest::Exists(path))
            .unwrap(),
        VerifierFsResponse::Exists(true)
    );
    let _host = f.host.create().unwrap();

    let mem_frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem_frozen.group_count(), 1);
}
