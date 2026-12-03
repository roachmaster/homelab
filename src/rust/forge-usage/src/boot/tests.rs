//! Boot registry and factory conformance tests for `forge-usage`.

use super::*;
use crate::boot::memory::{FakeUsageRpc, FakeUsageStore, MemorySeed, MemoryUsageFs};
use forge_core::bootstrap::{RegistrationError, Registry, ValidationError};
use forge_core::provider::{InstanceProvider, Singleton, Transient};
use serde_json::json;

// Conformance Test 1: register() performs zero I/O (bad paths pass register, fail at create)
#[test]
fn conformance_register_performs_zero_io() {
    let bad = Config::new("", "/var/lib/forge/usage");
    assert!(matches!(register(bad), Err(BootError::Configuration(_))));

    let cfg = Config::new("leonardo", "/nonexistent/forge-usage-boot-test");
    let group = register(cfg).expect("register succeeds without touching disk");
    let frozen = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .register(group)
        .unwrap()
        .freeze()
        .unwrap();
    let (((), _up), f) = frozen.into_factories();
    assert!(matches!(f.fs.create(), Err(BootError::Construction(_))));
}

// Conformance Test 2: duplicate group/binding rejection preserves Registry
#[test]
fn conformance_duplicate_rejection_preserves_registry() {
    let reg = Registry::new()
        .register(memory::register(MemorySeed::default()).unwrap())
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
    assert_eq!(dup.original().group_count(), 2);

    let reg = dup.into_parts().0;
    let conflict = reg
        .register(
            PreparedGroup::new("forge.usage.conflict", &[COLLECTOR_BINDING], &[], ()).unwrap(),
        )
        .expect_err("conflicting binding rejected");
    assert_eq!(
        conflict.reason(),
        &RegistrationError::BindingConflict {
            binding: COLLECTOR_BINDING.into(),
            owner: GROUP_ID.into(),
        }
    );
    let frozen = conflict
        .into_parts()
        .0
        .freeze()
        .expect("registry preserved");
    assert_eq!(frozen.group_count(), 2);
}

// Conformance Test 3: missing or misordered requires fails at Registry::freeze()
#[test]
fn conformance_missing_or_misordered_requires_fails_at_freeze() {
    let missing = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("missing store binding fails freeze");
    assert!(matches!(
        missing.reason(),
        ValidationError::MissingRequirement { group, binding }
            if group == GROUP_ID && binding == STORE_BINDING
    ));

    let misordered = Registry::new()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .register(memory::register(MemorySeed::default()).unwrap())
        .unwrap()
        .freeze()
        .expect_err("misordered store group fails freeze");
    assert!(matches!(
        misordered.reason(),
        ValidationError::DependencyOrder { group, .. } if group == GROUP_ID
    ));
}

// Conformance Test 4: register -> freeze -> create -> acquire -> execute over memory doubles
#[test]
fn conformance_register_freeze_create_acquire_execute_over_memory_doubles() {
    let store = FakeUsageStore::new();
    let rpc = FakeUsageRpc::returning(json!({"remaining_percent": 82}));
    let fs = MemoryUsageFs::new();
    fs.seed("/var/lib/forge/usage/meta.json", b"{}");

    let frozen = Registry::new()
        .register(
            memory::register(MemorySeed {
                store: store.clone(),
                rpc: rpc.clone(),
                fs: fs.clone(),
            })
            .unwrap(),
        )
        .unwrap()
        .register(register(Config::default()).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let (((), up), usage_f) = frozen.into_factories();
    let bound = usage_f
        .collector
        .bind(up.store.create().unwrap(), up.rpc.create().unwrap());
    let collector_prov = Singleton::new(bound.create().unwrap());
    let payload = collector_prov
        .acquire()
        .unwrap()
        .collect_once("codex", "default")
        .unwrap();
    assert_eq!(payload["remaining_percent"], 82);

    let stored = store
        .execute(UsageStoreRequest::LatestSnapshot {
            provider: "codex".into(),
        })
        .unwrap();
    assert!(matches!(
        stored,
        UsageStoreResponse::Snapshot(Some(v)) if v["remaining_percent"] == 82
    ));

    // Also exercise register_with uniform Factory<T> bundle.
    let single = Registry::new()
        .register(register_with(Config::default(), fs, store, rpc).unwrap())
        .unwrap()
        .freeze()
        .unwrap();
    let ((), gf) = single.into_factories();
    let fs_prov = Transient::new(gf.fs);
    assert_eq!(
        fs_prov
            .acquire()
            .unwrap()
            .execute(UsageFsRequest::Exists(PathBuf::from(
                "/var/lib/forge/usage/meta.json"
            )))
            .unwrap(),
        UsageFsResponse::Exists(true)
    );
}
