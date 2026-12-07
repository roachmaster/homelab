//! Boot registry and factory conformance tests for `forge-repo-tools`.

use super::super::*;
use crate::boot::memory::{MemoryQaDriver, MemoryRepoFs, MemoryRepoProcess, MemorySeed};
use crate::ports::{
    QaDriverOutcome, QaDriverRequest, RepoFsRequest, RepoFsResponse, RepoProcRequest,
};
use crate::process::FacadeRepoProcess;
use forge_clients::boot::FACADE_BINDING;
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};
use std::collections::BTreeMap;
use std::path::PathBuf;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config {
        repo_root: PathBuf::new(),
        rust_root: PathBuf::new(),
    };
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::for_repo_root("/nonexistent/forge-repo-tools-root");
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let cfg = Config::for_repo_root("/repo");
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
            PreparedGroup::new("forge.repo_tools.conflict", &[SERVICE_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: SERVICE_BINDING.into(),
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

// Conformance Test 3: downstream consumer requiring repo-tools bindings fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.repo_tools.test_consumer",
            &["forge.repo_tools.test_consumer.out"],
            &[SERVICE_BINDING, QA_DRIVER_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing repo-tools bindings fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register(Config::for_repo_root("/repo")).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered repo-tools group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let fs = MemoryRepoFs::new();
    fs.seed("/repo/Cargo.toml", b"[workspace]\n".to_vec());
    let proc = MemoryRepoProcess::ok(b"ok\n");
    let qa = MemoryQaDriver::returning(QaDriverOutcome::Passed);

    let frozen = Registry::new()
        .register(register_with(Config::for_repo_root("/repo"), fs, proc, qa).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let fs_prov = Singleton::new(f.fs.create().unwrap());
    let out = fs_prov
        .acquire()
        .unwrap()
        .execute(RepoFsRequest::ReadBytes(PathBuf::from("/repo/Cargo.toml")))
        .unwrap();
    assert_eq!(out, RepoFsResponse::Bytes(b"[workspace]\n".to_vec()));

    let qa_prov = Transient::new(f.qa_driver);
    let outcome = qa_prov
        .acquire()
        .unwrap()
        .execute(QaDriverRequest {
            script: PathBuf::from("/repo/qa.mjs"),
            assets: PathBuf::from("/repo/assets"),
            agent: PathBuf::from("/repo/agent"),
            fixture: PathBuf::from("/repo/fixture"),
            browser_output: PathBuf::from("/tmp/out"),
            env_overrides: BTreeMap::new(),
            timeout_secs: 30,
        })
        .unwrap();
    assert_eq!(outcome, QaDriverOutcome::Passed);

    let mem_frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    assert_eq!(mem_frozen.group_count(), 1);
}

#[test]
fn facade_registration_requires_process_binding_and_runs_over_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessSpyRecorder;

    let missing_facade = Registry::new()
        .register(register_with_facade(Config::for_repo_root("/repo")).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail repo-tools freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let missing_proc = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::for_repo_root("/repo")).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail repo-tools freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let double = MemoryProcessClient::allowing_unbounded();
    double.push_exit(0, b"clean\n", b"");
    double.push_exit(0, b"", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::for_repo_root("/repo")).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), repo_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();

    let proc_client = FacadeRepoProcess::new(facade.clone());
    let out = proc_client
        .execute(RepoProcRequest::captured("git", vec!["status".into()]))
        .unwrap();
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, b"clean\n");

    let qa_client = repo_factories.bind_qa_driver(facade.clone());
    let outcome = qa_client
        .execute(QaDriverRequest {
            script: PathBuf::from("/repo/qa.mjs"),
            assets: PathBuf::from("/repo/assets"),
            agent: PathBuf::from("/repo/agent"),
            fixture: PathBuf::from("/repo/fixture"),
            browser_output: PathBuf::from("/tmp/out"),
            env_overrides: BTreeMap::new(),
            timeout_secs: 30,
        })
        .unwrap();
    assert_eq!(outcome, QaDriverOutcome::Passed);

    let _svc = repo_factories.bind_service_with(MemoryRepoFs::new(), facade);
    assert_eq!(recorder.entries().len(), 2);
    assert_eq!(recorder.entries()[0].request.argv, vec!["git", "status"]);
    assert_eq!(recorder.entries()[1].request.argv[0], "node");
}
