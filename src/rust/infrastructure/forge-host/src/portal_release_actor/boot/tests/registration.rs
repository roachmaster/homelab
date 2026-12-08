//! Boot registry and factory conformance tests for `forge-portal-release-actor`.

use super::super::*;
use crate::portal_release_actor::boot::memory::{register_upstream, FakeSystem, MemoryProbe};
use forge_ci_common::boot::CLIENT_BINDING as JENKINS_CLIENT_BINDING;
use forge_clients::boot::FACADE_BINDING;
use forge_clients::process::PROCESS_BINDING as CLIENT_PROCESS_BINDING;
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};

// Conformance Test 1: register() performs zero I/O
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("relative/path");
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new("/nonexistent/forge-release-actor-root");
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new()
        .register(register_upstream().unwrap())
        .unwrap()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap();
    let (((), ()), f) = frozen.into_factories();
    assert!(matches!(f.system.create(), Err(BootError::Construction(_))));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register_upstream().unwrap())
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap();
    let dup = reg
        .register(register(Config::default()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new(
                "forge.portal_release_actor.conflict",
                &[PROBE_BINDING],
                &[],
                (),
            )
            .unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: PROBE_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    assert_eq!(conflict.into_parts().0.freeze().unwrap().group_count(), 2);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let missing = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing jenkins client binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, binding }
            if group == GROUP_ID && binding == JENKINS_CLIENT_BINDING
    ));

    let misordered = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .register(register_upstream().unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered upstream group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let sys = FakeSystem::new();
    sys.set_property("ActiveState", "active");
    let probe = MemoryProbe::default();

    let frozen = Registry::new()
        .register(register_with(Config::default(), sys.clone(), probe).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    let actor_prov = Singleton::new(f.actor.create().unwrap());
    let actor = actor_prov.acquire().unwrap();
    assert_eq!(
        actor
            .system
            .execute(SystemRequest::Show("ActiveState".into()))
            .unwrap(),
        SystemResponse::Property("active".into())
    );
    actor.system.execute(SystemRequest::Reload).unwrap();
    assert_eq!(sys.reload_count(), 1);

    let probe_prov = Transient::new(f.probe);
    let health = probe_prov
        .acquire()
        .unwrap()
        .execute(ProbeRequest {
            host: "127.0.0.1".into(),
            port: 18080,
            path: "/health".into(),
        })
        .unwrap();
    assert!(health.healthy);
}

#[test]
fn facade_registration_requires_process_binding_and_runs_over_spy_memory() {
    use forge_clients::boot::{register as register_clients, CoreMode, FacadeConfig};
    use forge_clients::process::boot::memory::MemoryProcessClient;
    use forge_clients::process::ProcessSpyRecorder;

    let missing_proc = Registry::new()
        .register(register_upstream().unwrap())
        .unwrap()
        .register(register_clients(FacadeConfig::empty()).unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("disabled process client must fail release-actor freeze");
    assert!(matches!(
        missing_proc.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == CLIENT_PROCESS_BINDING
    ));

    let missing_facade = Registry::new()
        .register(register_upstream().unwrap())
        .unwrap()
        .register(register_with_facade(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing facade binding must fail release-actor freeze");
    assert!(matches!(
        missing_facade.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == FACADE_BINDING
    ));

    let release_root =
        std::env::temp_dir().join(format!("forge-release-actor-facade-{}", std::process::id()));
    std::fs::create_dir_all(&release_root).unwrap();

    let double = MemoryProcessClient::new();
    double.push_exit(0, b"active\n", b"");
    let recorder = ProcessSpyRecorder::default();
    let cfg = FacadeConfig::empty().with_process(CoreMode::spy_memory(double, recorder.clone()));

    let frozen = Registry::new()
        .register(register_upstream().unwrap())
        .unwrap()
        .register(register_clients(cfg).unwrap())
        .unwrap()
        .register(register_with_facade(Config::new(&release_root)).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((((), ()), facade_factory), actor_factories) = frozen.into_factories();
    let facade = facade_factory.create().unwrap();
    let system_client = actor_factories.bind_system(facade).unwrap();
    let resp = system_client
        .execute(SystemRequest::Show("ActiveState".into()))
        .unwrap();
    assert_eq!(resp, SystemResponse::Property("active".into()));
    assert_eq!(recorder.entries().len(), 1);
    assert_eq!(
        recorder.entries()[0].request.argv[..2],
        ["/usr/bin/systemctl", "show"]
    );

    let _ = std::fs::remove_dir_all(&release_root);
}
