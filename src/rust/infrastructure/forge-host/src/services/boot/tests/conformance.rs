//! Boot registry and factory conformance tests for `forge-services`.

use super::super::{
    memory, register, register_with, register_with_facade, BootError, Config, ServiceRequest,
    ServiceResponse, GROUP_ID, MANAGER_BINDING,
};
use crate::services::boot::memory::{MemorySeed, MemoryServiceClient};
use forge_clients::boot::FACADE_BINDING;
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};
use std::collections::BTreeMap;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("relative/systemd", "/etc/services.yaml");
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new("/nonexistent/forge-services-units", "/etc/services.yaml");
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(
        f.manager.create(),
        Err(BootError::Construction(_))
    ));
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
            PreparedGroup::new("forge.services.conflict", &[MANAGER_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: MANAGER_BINDING.into(),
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

// Conformance Test 3: downstream consumer requiring MANAGER_BINDING fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.services.test_consumer",
            &["forge.services.test_consumer.out"],
            &[MANAGER_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing manager binding fails freeze");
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
        .expect_err("misordered services group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { provider, .. } if provider == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory double
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let client = MemoryServiceClient::new();
    client.seed_status(
        "forge-web.service",
        BTreeMap::from([("ActiveState".into(), "active".into())]),
    );

    let frozen = Registry::new()
        .register(register_with(Config::default(), client).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    let prov = Singleton::new(f.manager.create().unwrap());
    let resp = prov
        .acquire()
        .unwrap()
        .execute(ServiceRequest::Status {
            unit: "forge-web.service".into(),
        })
        .unwrap();
    assert!(matches!(
        resp,
        ServiceResponse::Properties(p) if p.get("ActiveState").map(String::as_str) == Some("active")
    ));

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

    let missing_proc = Registry::new()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail forge-services freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let missing_facade = Registry::new()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail forge-services freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let temp_root =
        std::env::temp_dir().join(format!("forge-services-facade-test-{}", std::process::id()));
    std::fs::create_dir_all(&temp_root).unwrap();

    let double = MemoryProcessClient::allowing_unbounded();
    double.push_exit(0, b"daemon-reloaded\n", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::new(&temp_root, "/etc/services.yaml")).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), facade_factory), svc_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let manager = svc_factories.bind_manager(facade).unwrap();
    let resp = manager
        .execute(ServiceRequest::RunCommand {
            argv: vec!["systemctl".into(), "daemon-reload".into()],
        })
        .unwrap();
    assert!(matches!(resp, ServiceResponse::Output(out) if out == "daemon-reloaded\n"));
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv,
        vec!["systemctl", "daemon-reload"]
    );

    let _ = std::fs::remove_dir_all(&temp_root);
}
