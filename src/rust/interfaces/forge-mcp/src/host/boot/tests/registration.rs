//! Boot registry and factory conformance tests for `forge-mcp-host`.

use crate::boot::MISSION_CONTROL_BINDING;
use crate::host::boot::memory::{register_mission_control, MemoryClient, MemorySeed};
use crate::host::boot::{
    assemble, register, register_with, BootError, Config, GROUP_ID, SERVER_BINDING,
};
use crate::host::FakePort;
use crate::{McRequest, McResponse, WorkView};
use forge_core::bootstrap::{PreparedGroup, RegistrationError, Registry, ValidationError};
use forge_core::io_client::IoClient;
use forge_core::provider::{Factory, InstanceProvider, Singleton, Transient};

// Conformance Test 1: register() performs zero I/O (bad config rejected purely, missing endpoints fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config {
        dispatch_url: "ftp://invalid".into(),
        ..Config::default()
    };
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let unconfigured = Config {
        pg_dsn: None,
        dispatch_url: "http://127.0.0.1:18080/v1/dispatch".into(),
        token: None,
        require_mission_control: false,
    };
    let group = register(unconfigured).expect("register succeeds without I/O");
    let frozen = Registry::new().register(group).unwrap().freeze().unwrap();
    let ((), f) = frozen.into_factories();
    assert!(matches!(
        f.live_client.create(),
        Err(BootError::Construction(_))
    ));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(register_mission_control(MemorySeed::default()).unwrap())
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
            PreparedGroup::new("forge.mcp_host.conflict", &[SERVER_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: SERVER_BINDING.into(),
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
        .expect_err("missing mission_control binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, binding }
            if group == GROUP_ID && binding == MISSION_CONTROL_BINDING
    ));

    let misordered = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .register(register_mission_control(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered mission_control group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over FakePort
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let client = MemoryClient::new();
    client.seed_work(WorkView {
        task_id: "t-1".into(),
        status: "queued".into(),
        agent_profile: "codex".into(),
        base_revision: "rev1".into(),
    });
    let frozen = Registry::new()
        .register(register_with(Config::default(), client, FakePort).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), f) = frozen.into_factories();
    let client_prov = Singleton::new(f.client.create().unwrap());
    let resp = client_prov
        .acquire()
        .unwrap()
        .execute(McRequest::WorkGet {
            task_id: "t-1".into(),
        })
        .unwrap();
    assert!(matches!(resp, McResponse::Work(v) if v.status == "queued"));

    let srv_prov = Transient::new(f.server);
    let _srv = srv_prov.acquire().unwrap();
    let host = assemble(Config::default()).unwrap();
    let _ = host.acquire().unwrap();
}
