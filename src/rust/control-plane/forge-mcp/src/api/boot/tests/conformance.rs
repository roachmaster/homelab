//! Boot registry and factory conformance tests for `forge-mcp`.

use crate::boot::memory::{self, FakePort, MemorySeed};
use crate::boot::{
    register_with, BootError, ClientFactory, Config, Factories, GROUP_ID, MISSION_CONTROL_BINDING,
};
use crate::contract::{McRequest, McResponse, WorkView};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton};

// Conformance Test 1: register() performs zero I/O (bad config rejected purely, construction fails at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config {
        default_events_limit: 0,
    };
    assert!(matches!(
        register_with(bad, FakePort::new()),
        Err(BootError::Configuration(_))
    ));

    let failing_group = PreparedGroup::new(
        GROUP_ID,
        &[MISSION_CONTROL_BINDING],
        &[],
        Factories {
            mission_control: ClientFactory {
                client: FakePort::new(),
                fail_on_create: true,
            },
        },
    )
    .unwrap();
    let frozen = Registry::new()
        .register(failing_group)
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(
        f.mission_control.create(),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register_with(Config::default(), FakePort::new()).unwrap())
        .unwrap();
    let dup = reg
        .register(register_with(Config::default(), FakePort::new()).unwrap())
        .expect_err("duplicate group rejected");
    assert_eq!(
        dup.reason(),
        &RegistrationError::DuplicateGroup(GROUP_ID.into())
    );
    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.mcp.conflict", &[MISSION_CONTROL_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: MISSION_CONTROL_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    assert_eq!(conflict.into_parts().0.freeze().unwrap().group_count(), 1);
}

// Conformance Test 3: downstream consumer requiring MISSION_CONTROL_BINDING fails when missing/misordered
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let consumer = || {
        PreparedGroup::new(
            "forge.mcp.test_consumer",
            &["forge.mcp.test_consumer.out"],
            &[MISSION_CONTROL_BINDING],
            (),
        )
        .unwrap()
    };
    let missing = Registry::new()
        .register(consumer())
        .unwrap()
        .freeze()
        .expect_err("missing mission_control binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { binding, .. } if binding == MISSION_CONTROL_BINDING
    ));

    let misordered = Registry::new()
        .register(consumer())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered provider fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { .. }
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over FakePort
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let port = FakePort::new();
    port.seed_work(WorkView {
        task_id: "t-1".into(),
        status: "queued".into(),
        agent_profile: "codex".into(),
        base_revision: "abc".into(),
    });
    let frozen = Registry::new()
        .register(memory::register(MemorySeed { port }).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    let prov = Singleton::new(f.mission_control.create().unwrap());
    let resp = prov
        .acquire()
        .unwrap()
        .execute(McRequest::WorkGet {
            task_id: "t-1".into(),
        })
        .unwrap();
    assert!(matches!(resp, McResponse::Work(v) if v.status == "queued"));
}
