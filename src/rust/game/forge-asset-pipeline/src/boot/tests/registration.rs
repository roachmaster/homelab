//! Boot registry and factory conformance tests for `forge-asset-pipeline`.

use crate::boot::memory::{self, MemoryAssetFs, MemoryRasterProcess, MemorySeed};
use crate::boot::{
    register, register_with, register_with_facade, BootError, Config, GROUP_ID, SERVICE_BINDING,
};
use crate::ports::{AssetFsRequest, AssetFsResponse, RasterProcRequest};
use crate::process::FacadeRasterProcess;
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
        default_scale: 4,
    };
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config {
        repo_root: PathBuf::from("/nonexistent/forge-asset-cook-repo"),
        default_scale: 4,
    };
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(Config::default()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    assert_eq!(dup.original().group_count(), 1);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.asset_cook.conflict", &[SERVICE_BINDING], &[], ()).unwrap(),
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

// Conformance Test 3: downstream consumer requiring asset-cook bindings fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.asset_cook.test_consumer",
            &["forge.asset_cook.test_consumer.out"],
            &[SERVICE_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing asset-cook binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { .. }
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered asset-cook group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let fs = MemoryAssetFs::new();
    fs.seed("/assets/level.json", b"{\"id\":\"lvl-1\"}".to_vec());
    let proc = MemoryRasterProcess::ok("png-ok");

    let frozen = Registry::new()
        .register(register_with(Config::default(), fs, proc).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();

    let fs_prov = Singleton::new(f.fs.create().unwrap());
    let bytes = fs_prov
        .acquire()
        .unwrap()
        .execute(AssetFsRequest::ReadBytes(PathBuf::from(
            "/assets/level.json",
        )))
        .unwrap();
    assert_eq!(
        bytes,
        AssetFsResponse::Bytes(b"{\"id\":\"lvl-1\"}".to_vec())
    );

    let proc_prov = Transient::new(f.process);
    let out = proc_prov
        .acquire()
        .unwrap()
        .execute(RasterProcRequest {
            program: "magick".into(),
            args: vec![],
            env_overrides: BTreeMap::new(),
        })
        .unwrap();
    assert_eq!(out.stdout, "png-ok");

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

    // Missing process binding in FacadeConfig fails at Registry::freeze().
    let missing_proc = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail asset-cook freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let double = MemoryProcessClient::allowing_unbounded();
    double.push_exit(0, b"png-facade-ok", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), cook_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let proc_client = FacadeRasterProcess::new(facade.clone());
    let resp = proc_client
        .execute(RasterProcRequest {
            program: "rsvg-convert".into(),
            args: vec!["--version".into()],
            env_overrides: BTreeMap::new(),
        })
        .unwrap();
    assert_eq!(resp.stdout, "png-facade-ok");
    let _svc = cook_factories.bind_service_with(MemoryAssetFs::new(), facade);
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv,
        vec!["rsvg-convert", "--version"]
    );
}
